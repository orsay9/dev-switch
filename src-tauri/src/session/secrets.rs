use super::*;
use crate::config::{Secret, SecretFormat, Variable};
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
    Migrate,
    Retire,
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

pub fn default_account() -> String {
    #[cfg(any(test, feature = "smoke"))]
    {
        "devuser".into()
    }
    #[cfg(not(any(test, feature = "smoke")))]
    {
        objc2_foundation::NSUserName().to_string()
    }
}
const LEGACY: &str = "app.devswitch.demo.secret.v1";
const UNVERIFIED: &str = "등록 후 Keychain을 확인하지 못했습니다. 참조를 유지했습니다. 접근 권한과 등록 상태를 확인하세요.";
const COLLISION: &str =
    "같은 주소의 Keychain 항목이 있습니다. 새로 등록하려면 다른 키 이름이나 계정을 사용하세요.";
struct Address {
    key: String,
    account: String,
    legacy: bool,
    marker: String,
}
impl Address {
    fn new(id: &str, s: &Secret) -> Result<Self> {
        let digest = account(id, &s.key, &s.secret_ref)?;
        let legacy = s.format.is_none();
        Ok(Self {
            key: s.key.clone(),
            legacy,
            account: if legacy {
                digest.clone()
            } else {
                // v0.2.2~3의 named 항목은 account 생략 시 키 이름이 실제 주소다.
                s.account.clone().unwrap_or_else(|| s.key.clone())
            },
            marker: if legacy {
                format!("DevSwitch:v1:{}", s.key)
            } else {
                format!("DevSwitch:v2:{digest}")
            },
        })
    }
    fn service(&self) -> &str {
        if self.legacy {
            LEGACY
        } else {
            &self.key
        }
    }
    fn label(&self) -> String {
        if self.legacy {
            format!("DevSwitch · {}", self.key)
        } else {
            self.key.clone()
        }
    }
    #[cfg(any(test, feature = "smoke"))]
    fn identity(&self) -> (String, String) {
        (self.service().into(), self.account.clone())
    }
}
impl Secret {
    fn previous(&self) -> Option<Secret> {
        Some(Secret {
            key: self.key.clone(),
            secret_ref: self.previous_ref.clone()?,
            format: None,
            previous_ref: None,
            account: None,
        })
    }
    fn legacy(&self) -> bool {
        self.secret_ref != EMPTY && self.format.is_none()
    }
}
fn secrets(set: &Set) -> impl Iterator<Item = &Secret> {
    let vars = match &set.data {
        Data::Environment { variables } => variables.as_slice(),
        _ => &[],
    };
    vars.iter().filter_map(|v| match v {
        Variable::Keychain(s) => Some(s),
        _ => None,
    })
}

#[derive(Default)]
pub(super) struct Vault {
    #[cfg(any(test, feature = "smoke"))]
    pub(super) items: BTreeMap<(String, String), (String, usize)>,
    #[cfg(any(test, feature = "smoke"))]
    pub(super) denied: bool,
    #[cfg(test)]
    pub(super) auth_error: Option<i32>,
    #[cfg(test)]
    pub(super) add_unverified: bool,
}

impl Vault {
    #[cfg(not(any(test, feature = "smoke")))]
    fn run(
        &self,
        op: Operation,
        target: &Address,
        companion: Option<&Address>,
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
                marker: *const c_char,
                legacy: bool,
                other_account: *const c_char,
                other_marker: *const c_char,
                unchanged: unsafe extern "C" fn(*const c_void) -> bool,
                config: *const c_void,
            ) -> i32;
        }
        unsafe extern "C" fn unchanged(ptr: *const c_void) -> bool {
            // SAFETY: ds_keychain only calls back synchronously on the caller's thread.
            unsafe { ptr.cast::<SavedConfig<'_>>().as_ref() }.is_some_and(SavedConfig::unchanged)
        }
        let marker = CString::new(target.marker.as_str()).map_err(|_| ERROR)?;
        let other_account =
            CString::new(companion.map_or("", |v| v.account.as_str())).map_err(|_| ERROR)?;
        let other_marker =
            CString::new(companion.map_or("", |v| v.marker.as_str())).map_err(|_| ERROR)?;
        let account = CString::new(target.account.as_str()).map_err(|_| ERROR)?;
        let key = CString::new(target.key.as_str()).map_err(|_| ERROR)?;
        let name = CString::new(name).map_err(|_| ERROR)?;
        let ptr = config.map_or(std::ptr::null(), |c| std::ptr::from_ref(c).cast());
        // SAFETY: All borrowed strings and the config remain live until the call returns.
        let status = unsafe {
            ds_keychain(
                op as i32,
                account.as_ptr(),
                key.as_ptr(),
                name.as_ptr(),
                marker.as_ptr(),
                target.legacy,
                other_account.as_ptr(),
                other_marker.as_ptr(),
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
            -7 => Err(COLLISION.into()),
            -8 => Err(UNVERIFIED.into()),
            _ => Err(ERROR.into()),
        }
    }

    fn status(&self, target: &Address) -> Result<bool> {
        #[cfg(any(test, feature = "smoke"))]
        {
            let _ = Operation::Status;
            #[cfg(feature = "smoke")]
            if let Some(dir) = std::env::var_os("DEVSWITCH_SMOKE_DIR") {
                match fs::read_to_string(PathBuf::from(dir).join("mock-vault")).as_deref() {
                    Ok("legacy-missing") if target.legacy => return Ok(false),
                    Ok("legacy-unknown") if target.legacy => return Err(ERROR.into()),
                    Ok("missing") => return Ok(false),
                    Ok("unknown") => return Err(ERROR.into()),
                    _ => {}
                }
            }
            if self.denied {
                return Err(ERROR.into());
            }
            match self.items.get(&target.identity()) {
                Some((marker, _)) if marker == &target.marker => Ok(true),
                Some(_) => Err(COLLISION.into()),
                None => Ok(false),
            }
        }
        #[cfg(not(any(test, feature = "smoke")))]
        self.run(Operation::Status, target, None, "", None)
    }
    fn apply(
        &mut self,
        op: Operation,
        target: &Address,
        other: Option<&Address>,
        name: &str,
        config: &SavedConfig<'_>,
    ) -> Result<()> {
        #[cfg(any(test, feature = "smoke"))]
        {
            let _ = name;
            let found = self.status(target)?;
            if let Some(other) = other {
                if !self.status(other)? {
                    return Err(CHANGED.into());
                }
            }
            if op != Operation::Add {
                #[cfg(test)]
                if let Some(error) = self.auth_error {
                    Self::result(error)?;
                }
                #[cfg(feature = "smoke")]
                if let Some(dir) = std::env::var_os("DEVSWITCH_SMOKE_DIR") {
                    crate::smoke::mock_authorization(&PathBuf::from(dir))?;
                }
            }
            if !config.unchanged() {
                return Err(CHANGED.into());
            }
            let identity = target.identity();
            match op {
                Operation::Add | Operation::Migrate if !found => {
                    #[cfg(test)]
                    if self.add_unverified {
                        return Err(UNVERIFIED.into());
                    }
                    self.items.insert(identity, (target.marker.clone(), 1));
                }
                Operation::Replace if found => self.items.get_mut(&identity).unwrap().1 += 1,
                Operation::Remove | Operation::Retire => {
                    self.items.remove(&identity);
                }
                _ => return Err(ERROR.into()),
            }
        }
        #[cfg(not(any(test, feature = "smoke")))]
        if self.run(op, target, other, name, Some(config))?
            == matches!(op, Operation::Remove | Operation::Retire)
        {
            return Err(ERROR.into());
        }
        Ok(())
    }

    fn view(&self, id: &str, s: &Secret) -> Result<serde_json::Value> {
        let mut v = serde_json::json!({"source":"keychain","key":s.key,"state":"empty","account":s.account});
        if s.secret_ref != EMPTY {
            let address = Address::new(id, s)?;
            v["state"] = match self.status(&address) {
                Ok(true) => "registered",
                Ok(false) => "missing",
                Err(_) => "unknown",
            }
            .into();
            v["legacy"] = address.legacy.into();
            v["label"] = address.label().into();
            v["service"] = address.service().into();
            if address.legacy || s.previous_ref.is_some() {
                // 중단 후 재시도는 이미 저장한 새 주소를 그대로 사용한다.
                v["migrationAccount"] = if address.legacy {
                    default_account().into()
                } else {
                    address.account.clone().into()
                };
            }
            v["account"] = address.account.into();
            if let Some(old) = s.previous() {
                v["previous"] = self.view(id, &old)?;
            }
        }
        Ok(v)
    }
}

pub(super) fn validate(set: &Set) -> Result<()> {
    for (key, v) in set.variables()? {
        match v {
            Variable::Keychain(s) => {
                if s.secret_ref == EMPTY {
                    if s.format.is_some() || s.previous_ref.is_some() {
                        return Err(ERROR.into());
                    }
                } else {
                    Address::new(&set.id, s)?;
                    if let Some(old) = s.previous() {
                        if s.legacy() || s.secret_ref == old.secret_ref {
                            return Err(ERROR.into());
                        }
                        Address::new(&set.id, &old)?;
                    }
                }
            }
            Variable::Plain { .. } => check_variable_name(key)?,
            _ => {}
        }
    }
    Ok(())
}

// 미등록 키만 계정을 편집한다. 등록 시도 이후에는 주소와 참조를 함께 복원한다.
pub(super) fn prepare(old: Option<&Set>, draft: &mut Option<Set>) -> Result<()> {
    let mut refs: BTreeMap<_, _> = old
        .into_iter()
        .flat_map(secrets)
        .map(|s| (s.key.as_str(), s))
        .collect();
    if let Some(Set {
        data: Data::Environment { variables },
        ..
    }) = draft
    {
        for v in variables {
            if let Variable::Keychain(s) = v {
                if !s.secret_ref.is_empty() || s.format.is_some() || s.previous_ref.is_some() {
                    return Err("Keychain 참조는 직접 지정할 수 없습니다.".into());
                }
                if let Some(saved) = refs.remove(s.key.as_str()) {
                    if saved.secret_ref != EMPTY {
                        if s.account.is_some() {
                            return Err("등록한 계정은 변경할 수 없습니다.".into());
                        }
                        *s = saved.clone();
                        continue;
                    }
                    if s.account.is_none() {
                        s.account.clone_from(&saved.account);
                    }
                }
                s.secret_ref = EMPTY.into();
            }
        }
    }
    if refs.values().any(|s| s.secret_ref != EMPTY) {
        return Err("삭제하거나 키를 바꾸기 전에 먼저 Keychain 등록을 해제하세요.".into());
    }
    Ok(())
}

impl<E: Environment> Session<E> {
    #[cfg(feature = "smoke")]
    pub fn seed_legacy_fixture(&mut self) -> Result<()> {
        for set in &self.config.sets {
            for s in secrets(set).filter(|s| s.legacy()) {
                let addr = Address::new(&set.id, s)?;
                self.vault.items.insert(addr.identity(), (addr.marker, 1));
            }
        }
        Ok(())
    }
    pub(super) fn view(&self, set: &Set) -> Result<serde_json::Value> {
        let Data::Environment { variables } = &set.data else {
            return Ok(serde_json::json!(set.data));
        };
        let mut visible = Vec::new();
        for v in variables {
            visible.push(match v {
                Variable::Plain { key, .. } => {
                    serde_json::json!({"source":"plain","key":key,"redacted":true})
                }
                Variable::KeepPlain { .. } => return Err("일반 변수 값이 없습니다.".into()),
                Variable::Keychain(s) => self.vault.view(&set.id, s)?,
            });
        }
        Ok(serde_json::json!({"kind":"environment","variables":visible}))
    }

    fn save_secret(&mut self, id: &str, secret: Secret) -> Result<()> {
        self.check_config()?;
        let mut next = self.config.clone();
        let set = next.sets.iter_mut().find(|s| s.id == id).ok_or(ERROR)?;
        let Data::Environment { variables } = &mut set.data else {
            return Err(ERROR.into());
        };
        let var = variables
            .iter_mut()
            .find(|v| matches!(v,Variable::Keychain(s) if s.key==secret.key))
            .ok_or(ERROR)?;
        *var = Variable::Keychain(secret);
        validate(set)?;
        next.store(&self.path.join("config.json"))?;
        self.config = next;
        self.check_config()
    }

    #[cfg(test)]
    pub fn secret(&mut self, id: &str, key: &str, op: Operation) -> Result<()> {
        self.change_secret(id, key, op, None)
    }

    pub fn change_secret(
        &mut self,
        id: &str,
        key: &str,
        op: Operation,
        migration_account: Option<String>,
    ) -> Result<()> {
        self.check_config()?;
        let set = self.find(id)?;
        if self.journal.contains_key(id) {
            return Err("먼저 세트를 꺼주세요.".into());
        }
        let name = set.name.clone();
        let saved = secrets(set).find(|s| s.key == key).ok_or(ERROR)?.clone();
        let mut current = saved.clone();
        let fresh = saved.secret_ref == EMPTY;
        let migrate = op == Operation::Migrate;
        if migration_account.is_some() && !(migrate && saved.legacy()) {
            return Err(CHANGED.into());
        }
        if fresh && op != Operation::Add
            || op == Operation::Add && (saved.legacy() || saved.previous_ref.is_some())
            || migrate && !saved.legacy() && saved.previous_ref.is_none()
        {
            return Err(ERROR.into());
        }
        let intent = fresh || migrate && saved.legacy();
        if intent {
            if migrate {
                current.previous_ref = Some(saved.secret_ref.clone());
            }
            current.secret_ref = Uuid::new_v4().to_string();
            current.format = Some(SecretFormat::Named);
            let account = if migrate {
                migration_account
            } else {
                saved.account.clone()
            }
            .unwrap_or_else(default_account);
            if !crate::config::valid_metadata(&account) {
                return Err("Keychain 계정을 입력하고 제어 문자를 제거하세요.".into());
            }
            current.account = Some(account);
        }
        let active = Address::new(id, &current)?;
        let old = current
            .previous()
            .map(|item| Address::new(id, &item))
            .transpose()?;
        let (target, other) = match op {
            Operation::Retire => (old.as_ref().ok_or(ERROR)?, Some(&active)),
            Operation::Migrate => (&active, Some(old.as_ref().ok_or(ERROR)?)),
            // 새 등록 해제는 이전 주소로 되돌아간다. 유지할 항목도 인증 전후에 검증한다.
            Operation::Remove => (&active, old.as_ref()),
            _ => (&active, None),
        };
        if let Some(other) = other {
            if !self.vault.status(other)? {
                return Err(CHANGED.into());
            }
        }
        if matches!(op, Operation::Add | Operation::Migrate) {
            for set in &self.config.sets {
                for entry in
                    secrets(set).filter(|s| s.secret_ref != EMPTY && (set.id != id || s.key != key))
                {
                    for item in std::iter::once(entry).chain(entry.previous().as_ref()) {
                        let reserved = Address::new(&set.id, item)?;
                        if reserved.service() == target.service()
                            && reserved.account == target.account
                        {
                            return Err(COLLISION.into());
                        }
                    }
                }
            }
        }
        if intent {
            if self.vault.status(target)? {
                return Err(COLLISION.into());
            }
            // SecItemAdd 직후 중단돼도 두 항목을 추적한다. 확인된 부재에서만 되돌린다.
            self.save_secret(id, current.clone())?;
        }
        let guard = SavedConfig {
            path: &self.path.join("config.json"),
            expected: &self.config,
        };
        if let Err(e) = self.vault.apply(op, target, other, &name, &guard) {
            if intent
                && e != UNVERIFIED
                && (e == COLLISION || self.vault.status(target) == Ok(false))
            {
                self.save_secret(id, saved)?;
            }
            return Err(e);
        }
        if !guard.unchanged() {
            return Err(CHANGED.into());
        }
        match op {
            Operation::Remove => {
                current = current.previous().unwrap_or_else(|| Secret {
                    secret_ref: EMPTY.into(),
                    account: None,
                    format: None,
                    ..current
                });
                self.save_secret(id, current)
            }
            Operation::Retire => {
                current.previous_ref = None;
                self.save_secret(id, current)
            }
            _ if self.vault.status(target)? => Ok(()),
            _ => Err(ERROR.into()),
        }
    }
}
