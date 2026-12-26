use super::*;
use crate::config::Variable;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const EMPTY: &str = "unregistered";
const ERROR: &str = "Keychain 상태나 소유권을 확인하지 못했습니다. 항목과 접근 권한을 확인하세요.";
const CHANGED: &str =
    "확인 중 설정이나 Keychain 항목이 바뀌었습니다. 상태를 확인하고 다시 시도하세요.";

// 대화상자가 열린 사이 다른 프로세스에서 설정을 변경했는지 쓰기 직전에 확인한다.
struct SavedConfig<'a> {
    path: &'a std::path::Path,
    expected: &'a Config,
}

impl SavedConfig<'_> {
    fn unchanged(&self) -> bool {
        Config::read(self.path).is_ok_and(|current| &current == self.expected)
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
#[repr(i32)]
pub enum Operation {
    #[serde(skip)]
    Status = 0,
    Add,
    Replace,
    Remove,
}

fn secrets(set: &Set) -> impl Iterator<Item = (&str, &str)> {
    let vars = match &set.data {
        Data::Environment { variables } => variables.as_slice(),
        _ => &[],
    };
    vars.iter().filter_map(|v| match v {
        Variable::Keychain { key, secret_ref } => Some((key.as_str(), secret_ref.as_str())),
        _ => None,
    })
}

fn account(id: &str, key: &str, reference: &str) -> Result<String> {
    let uuid = Uuid::parse_str(reference).map_err(|_| ERROR)?;
    if uuid.to_string() != reference || uuid.get_version_num() != 4 {
        return Err(ERROR.into());
    }
    let mut hash = Sha256::new();
    hash.update(uuid.as_bytes());
    hash.update((id.len() as u64).to_be_bytes());
    hash.update(id);
    hash.update(key);
    use std::fmt::Write;
    let mut address = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(address, "{byte:02x}").unwrap();
    }
    Ok(address)
}

// Only app-generated references from a saved set can reach the adapter.
#[derive(Default)]
pub(super) struct Vault {
    #[cfg(any(test, feature = "smoke"))]
    pub(super) items: BTreeMap<String, usize>,
    #[cfg(any(test, feature = "smoke"))]
    pub(super) denied: bool,
    #[cfg(test)]
    pub(super) auth_error: Option<i32>,
}
impl Vault {
    #[cfg(not(any(test, feature = "smoke")))]
    fn run(
        &self,
        op: Operation,
        account: &str,
        key: &str,
        name: &str,
        config: Option<&SavedConfig<'_>>,
    ) -> Result<bool> {
        use std::ffi::{c_char, c_void, CString};
        unsafe extern "C" {
            fn ds_keychain(
                op: i32,
                account: *const c_char,
                key: *const c_char,
                name: *const c_char,
                unchanged: unsafe extern "C" fn(*const c_void) -> bool,
                config: *const c_void,
            ) -> i32;
        }
        unsafe extern "C" fn unchanged(ptr: *const c_void) -> bool {
            // SAFETY: ds_keychain only calls back synchronously on the caller's thread.
            unsafe { ptr.cast::<SavedConfig<'_>>().as_ref() }.is_some_and(SavedConfig::unchanged)
        }
        let account = CString::new(account).map_err(|_| ERROR)?;
        let key = CString::new(key).map_err(|_| ERROR)?;
        let name = CString::new(name).map_err(|_| ERROR)?;
        let ptr = config.map_or(std::ptr::null(), |c| std::ptr::from_ref(c).cast());
        // SAFETY: All borrowed strings and the config remain live until the call returns.
        let status = unsafe {
            ds_keychain(
                op as i32,
                account.as_ptr(),
                key.as_ptr(),
                name.as_ptr(),
                unchanged,
                ptr,
            )
        };
        Self::result(status)
    }

    #[cfg(any(test, not(feature = "smoke")))]
    fn result(status: i32) -> Result<bool> {
        match status {
            0 => Ok(false),
            1 => Ok(true),
            -2 => Err("취소했습니다.".into()),
            -3 => Err("비밀값은 1~4096바이트로 입력하세요.".into()),
            -4 => Err("Mac 본인 인증을 사용할 수 없습니다. 변경하지 않았습니다.".into()),
            -5 => Err("Mac 본인 인증에 실패했습니다. 변경하지 않았습니다.".into()),
            -6 => Err(CHANGED.into()),
            _ => Err(ERROR.into()),
        }
    }

    fn status(&self, account: &str, key: &str) -> Result<bool> {
        #[cfg(any(test, feature = "smoke"))]
        {
            let _ = (key, Operation::Status);
            #[cfg(feature = "smoke")]
            if let Some(dir) = std::env::var_os("DEVSWITCH_SMOKE_DIR") {
                let path = std::path::PathBuf::from(dir).join("mock-vault");
                match std::fs::read_to_string(path).as_deref() {
                    Ok("missing") => return Ok(false),
                    Ok("unknown") => return Err(ERROR.into()),
                    _ => {}
                }
            }
            if self.denied {
                return Err(ERROR.into());
            }
            Ok(self.items.contains_key(account))
        }
        #[cfg(not(any(test, feature = "smoke")))]
        self.run(Operation::Status, account, key, "", None)
    }

    fn apply(
        &mut self,
        op: Operation,
        account: &str,
        key: &str,
        name: &str,
        config: &SavedConfig<'_>,
    ) -> Result<()> {
        #[cfg(any(test, feature = "smoke"))]
        {
            let _ = name;
            let found = self.status(account, key)?;
            if matches!(op, Operation::Replace | Operation::Remove) {
                #[cfg(test)]
                if let Some(error) = self.auth_error {
                    Self::result(error)?;
                }
                #[cfg(feature = "smoke")]
                if let Some(dir) = std::env::var_os("DEVSWITCH_SMOKE_DIR") {
                    crate::smoke::mock_authorization(&std::path::PathBuf::from(dir))?;
                }
            }
            if !config.unchanged() {
                return Err(CHANGED.into());
            }
            match op {
                Operation::Add if !found => {
                    self.items.insert(account.into(), 1);
                }
                Operation::Replace if found => *self.items.get_mut(account).unwrap() += 1,
                Operation::Remove => {
                    self.items.remove(account);
                }
                _ => return Err(ERROR.into()),
            }
        }
        #[cfg(not(any(test, feature = "smoke")))]
        if self.run(op, account, key, name, Some(config))? != (op != Operation::Remove) {
            return Err(ERROR.into());
        }
        Ok(())
    }
}

pub(super) fn validate(set: &Set) -> Result<()> {
    for (key, variable) in set.variables()? {
        match variable {
            Variable::Keychain { secret_ref, .. } if secret_ref != EMPTY => {
                account(&set.id, key, secret_ref)?;
            }
            Variable::Plain { .. } => check_variable_name(key)?,
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn resolve_plain(source: Option<&Set>, draft: &mut Set) -> Result<()> {
    if let Data::Environment { variables } = &mut draft.data {
        for v in variables {
            if let Variable::KeepPlain { key } = v {
                let value = source
                    .ok_or("기존 세트를 찾을 수 없습니다.")?
                    .plain_value(key)?;
                *v = Variable::Plain {
                    key: std::mem::take(key),
                    value: value.to_owned(),
                };
            }
        }
    }
    Ok(())
}

pub(super) fn prepare(old: Option<&Set>, draft: &mut Option<Set>) -> Result<()> {
    let mut refs: BTreeMap<_, _> = old.into_iter().flat_map(secrets).collect();
    if let Some(Set {
        data: Data::Environment { variables },
        ..
    }) = draft
    {
        for v in variables {
            if let Variable::Keychain { key, secret_ref } = v {
                if !secret_ref.is_empty() {
                    return Err("외부 Keychain 참조를 지정할 수 없습니다.".into());
                }
                *secret_ref = refs.remove(key.as_str()).unwrap_or(EMPTY).into();
            }
        }
    }
    if refs.values().any(|r| *r != EMPTY) {
        return Err("삭제하거나 키를 바꾸기 전에 먼저 Keychain 등록을 해제하세요.".into());
    }
    Ok(())
}

impl<E: Environment> Session<E> {
    pub(super) fn view(&self, set: &Set) -> Result<serde_json::Value> {
        let Data::Environment { variables } = &set.data else {
            return Ok(serde_json::json!(set.data));
        };
        let mut visible = Vec::new();
        for v in variables {
            match v {
                Variable::Plain { key, .. } => {
                    visible.push(serde_json::json!({"source":"plain","key":key,"redacted":true}));
                }
                Variable::KeepPlain { .. } => return Err("일반 변수 값이 없습니다.".into()),
                Variable::Keychain { key, secret_ref } => {
                    let mut lookup = None;
                    let state = if secret_ref == EMPTY {
                        "empty"
                    } else {
                        let address = account(&set.id, key, secret_ref)?;
                        match self.vault.status(&address, key) {
                            Ok(true) => {
                                lookup = Some(address);
                                "registered"
                            }
                            Ok(false) => "missing",
                            Err(_) => "unknown",
                        }
                    };
                    visible.push(serde_json::json!({"source":"keychain","key":key,"state":state,"account":lookup}));
                }
            }
        }
        Ok(serde_json::json!({"kind":"environment","variables":visible}))
    }

    fn save_ref(&mut self, id: &str, key: &str, value: &str) -> Result<()> {
        self.check_config()?;
        let mut next = self.config.clone();
        let set = next.sets.iter_mut().find(|s| s.id == id).ok_or(ERROR)?;
        let Data::Environment { variables } = &mut set.data else {
            return Err(ERROR.into());
        };
        let reference = variables
            .iter_mut()
            .find_map(|v| match v {
                Variable::Keychain { key: k, secret_ref } if k == key => Some(secret_ref),
                _ => None,
            })
            .ok_or(ERROR)?;
        *reference = value.into();
        next.store(&self.path.join("config.json"))?;
        self.config = next;
        Ok(())
    }

    pub fn secret(&mut self, id: &str, key: &str, op: Operation) -> Result<()> {
        self.check_config()?;
        let set = self.find(id)?;
        if self.journal.contains_key(id) {
            return Err("먼저 세트를 꺼주세요.".into());
        }
        let name = set.name.clone();
        let mut reference = secrets(set)
            .find(|(k, _)| *k == key)
            .ok_or(ERROR)?
            .1
            .to_owned();
        let fresh = reference == EMPTY;
        if fresh {
            if op != Operation::Add {
                return Err(ERROR.into());
            }
            // Persist the address first: even a crash after SecItemAdd cannot orphan it.
            reference = Uuid::new_v4().to_string();
            self.save_ref(id, key, &reference)?;
        }
        let address = account(id, key, &reference)?;
        let saved = SavedConfig {
            path: &self.path.join("config.json"),
            expected: &self.config,
        };
        if let Err(error) = self.vault.apply(op, &address, key, &name, &saved) {
            // If creation failed ambiguously, retain the address unless absence is confirmed.
            if fresh && self.vault.status(&address, key) == Ok(false) {
                self.save_ref(id, key, EMPTY)?;
            }
            return Err(error);
        }
        if op == Operation::Remove {
            self.save_ref(id, key, EMPTY)?;
        }
        Ok(())
    }
}
