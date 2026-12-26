mod apply_profile;
pub mod dotenv;
mod profiles;
mod replacement;
pub use replacement::Proposal;
mod snapshot;
mod variables;
pub use snapshot::Snapshot;
use variables::{check_variable_name, plain_variables, read_journal};
pub mod secrets;
pub mod zsh;
use crate::{
    config::{Config, Data, Result, Set},
    environment::Environment,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    path::PathBuf,
};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Record {
    session: String,
    // 기존 값이 비어 있지 않으면 변경 자체를 거부한다.
    empty: bool,
    confirmed: bool,
    written: String,
}
type Journal = BTreeMap<String, BTreeMap<String, Record>>;

pub struct Session<E> {
    choice: Option<(String, replacement::Choice)>,
    selected_profile: Option<String>,
    owned: HashSet<String>,
    config: Config,
    vault: secrets::Vault,
    path: PathBuf,
    journal: Journal,
    env: E,
    hosts: crate::hosts::Hosts,
    proxies: crate::proxy::Manager,
    errors: BTreeMap<String, String>,
    _lock: File,
}

impl<E: Environment> Session<E> {
    pub fn configure_zsh(&self, home: &std::path::Path, enable: bool) -> Result<()> {
        if enable {
            self.check_config()?;
            self.check_journal()?;
        }
        zsh::configure(&self.path, home, enable)
    }
    #[cfg(test)]
    pub fn has_records(&self) -> bool {
        !self.proxies.ids().is_empty()
            || !self.journal.is_empty()
            || self.hosts.needs_recovery().unwrap_or(true)
    }
    pub fn open(path: PathBuf, env: E) -> Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

        // Even an empty Proxy marker exposes its VIP in the filename.
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)
            .map_err(|_| "Mac 설정 폴더를 만들 수 없습니다.")?;
        let directory = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|_| "Mac 설정 폴더를 확인하세요.")?;
        let mut permissions = directory
            .metadata()
            .map_err(|_| "설정 폴더 권한 조회 실패")?
            .permissions();
        if permissions.mode() & 0o077 != 0 {
            permissions.set_mode(permissions.mode() & !0o077);
            directory
                .set_permissions(permissions)
                .map_err(|_| "설정 폴더 접근 제한 실패")?;
        }
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path.join("lock"))
            .map_err(|_| "세션 잠금 실패")?;
        lock.try_lock()
            .map_err(|_| "다른 DevSwitch가 실행 중입니다. 한 앱만 실행하세요.")?;
        let proxies = crate::proxy::Manager::default();
        let pending = proxies.pending(&path);
        let file = path.join("config.json");
        let config = match Config::read(&file) {
            Ok(config) => config,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if ["recovery.json", "hosts-state.json", "switch-pending.json"]
                    .iter()
                    .any(|name| path.join(name).try_exists().unwrap_or(true))
                {
                    return Err(
                        "복원 기록은 있지만 설정 파일이 없습니다. 원본을 확인하세요.".into(),
                    );
                }
                let empty = Config::parse(r#"{"version":1,"sets":[]}"#)?;
                // 설정이 유실된 상태에서는 읽기 전용으로 잔여 VIP를 보여 준다.
                if pending.is_ok_and(|ips| ips.is_empty()) {
                    empty.store(&file)?;
                }
                empty
            }
            _ => {
                return Err(
                    "설정 파일 형식과 권한을 확인하세요. 원본은 변경하지 않았습니다.".into(),
                )
            }
        };
        for set in &config.sets {
            if matches!(set.data, Data::Environment { .. }) {
                secrets::validate(set)?;
            }
        }
        let journal = read_journal(&path)?;
        let mut owned = HashSet::new();
        for (id, records) in &journal {
            let vars = plain_variables(
                config
                    .sets
                    .iter()
                    .find(|s| s.id == *id)
                    .ok_or("복원할 세트가 없습니다.")?,
            )?;
            if records.is_empty()
                || records
                    .iter()
                    .any(|(k, r)| vars.get(k) != Some(&r.written) || !owned.insert(k))
            {
                return Err("복원 기록과 설정이 다릅니다. 파일을 확인하세요.".into());
            }
        }
        Ok(Self {
            choice: None,
            selected_profile: None,
            owned: HashSet::new(),
            hosts: crate::hosts::Hosts::open(&path)?,
            proxies,
            config,
            vault: secrets::Vault::default(),
            path,
            journal,
            env,
            errors: BTreeMap::new(),
            _lock: lock,
        })
    }

    fn find(&self, id: &str) -> Result<&Set> {
        self.config
            .sets
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| "세트를 다시 선택하세요.".into())
    }

    pub fn stop_proxies(&mut self) -> Result<()> {
        let mut result = Ok(());
        for id in self.proxies.ids() {
            if let Err(e) = self.proxies.stop(&self.path, &id) {
                result = Err(e);
            }
        }
        result
    }

    pub fn move_set(&mut self, id: &str, to: &str) -> Result<()> {
        self.choice = None;
        self.config.move_set(&self.path.join("config.json"), id, to)
    }

    pub fn duplicate(&mut self, source: &str, mut draft: Set) -> Result<()> {
        let original = self.find(source)?;
        if matches!(original.data, Data::RetiredTcp { .. })
            || std::mem::discriminant(&original.data) != std::mem::discriminant(&draft.data)
        {
            return Err("복제할 세트의 종류를 확인하세요.".into());
        }
        // 원본에서 미열람 일반 값만 가져온다. 새 세트 저장 경로에는 기존 Keychain 참조를 넘기지 않는다.
        secrets::resolve_plain(Some(original), &mut draft)?;
        self.edit(String::new(), Some(draft))
    }

    pub fn edit(&mut self, id: String, mut draft: Option<Set>) -> Result<()> {
        self.choice = None;
        if self.interrupted()?.is_some_and(|r| r.affects(&id)) {
            return Err("전환 상태를 먼저 확인하세요.".into());
        }
        let mut next = self.config.clone();
        let old = if id.is_empty() {
            None
        } else {
            Some(self.find(&id)?)
        };
        if old.is_some_and(|set| matches!(set.data, Data::Environment { .. }) && !set.locked()) {
            self.check_journal()?;
        }
        if let Some(set) = &mut draft {
            secrets::resolve_plain(old, set)?;
        }
        secrets::prepare(old, &mut draft)?;
        if let Some(set) = &draft {
            if matches!(set.data, Data::Environment { .. }) {
                secrets::validate(set)?;
            }
        }
        if id.is_empty() {
            next.sets.push(draft.ok_or("세트가 없습니다.")?);
        } else {
            let old = self.find(&id)?;
            if matches!(old.data, Data::Proxy { .. }) {
                self.proxies.recovered(&self.path, old)?;
            }
            if draft.as_ref().is_none_or(|s| s.data != old.data) {
                let protected_host = matches!(old.data, Data::Hosts { .. })
                    && self.hosts.status(&self.config)?.protected.contains(&id);
                if self.proxies.contains(&id) || self.journal.contains_key(&id) || protected_host {
                    return Err("먼저 세트를 끄고 복원 상태를 확인하세요.".into());
                }
            }
            if let Some(new) = draft {
                if new.id != id {
                    return Err("ID 변경 불가".into());
                }
                *next.sets.iter_mut().find(|s| s.id == id).unwrap() = new;
            } else {
                next.sets.retain(|s| s.id != id);
            }
        }
        self.check_config()?;
        next.store(&self.path.join("config.json"))?;
        self.config = next;
        self.errors.remove(&id);
        Ok(())
    }

    fn check_config(&self) -> Result<()> {
        if Config::read(&self.path.join("config.json"))
            .map_err(|_| "설정 파일 형식과 권한을 확인하세요.")?
            != self.config
        {
            return Err("설정이 외부에서 변경됐습니다. 다시 시작하세요.".into());
        }
        Ok(())
    }

    fn has_hosts_sets(&self) -> bool {
        self.config
            .sets
            .iter()
            .any(|s| matches!(s.data, Data::Hosts { .. }))
    }

    pub fn switch(&mut self, id: &str, target: bool) -> Result<()> {
        let result = self.switch_set(id, target);
        if !target && result.is_ok() {
            self.owned.remove(id);
        }
        result
    }

    fn switch_set(&mut self, id: &str, target: bool) -> Result<()> {
        self.choice = None;
        if matches!(self.find(id)?.data, Data::Proxy { .. }) {
            self.errors.remove(id);
            if !target {
                self.proxies.recovered(&self.path, self.find(id)?)?;
                return self.proxies.stop(&self.path, id);
            }
            self.check_config()?;
            let set = self.find(id)?.clone();
            let result = self.proxies.start(&self.path, &set);
            if let Err(reason) = &result {
                self.errors.insert(id.into(), reason.clone());
            }
            return result;
        }
        if self.find(id)?.locked() {
            return Err("Keychain 항목은 전환할 수 없습니다.".into());
        }
        self.check_config()?;
        let is_hosts = matches!(self.find(id)?.data, Data::Hosts { .. });
        if !is_hosts {
            self.check_journal()?;
        }
        self.errors.remove(id);
        let result = if is_hosts {
            self.hosts.change(&self.config, Some((id, target)))
        } else if target {
            self.enable(id, None)
        } else {
            self.restore(id)
        };
        if let Err(message) = &result {
            self.errors.insert(id.into(), message.clone());
        } else if !target {
            // 같은 종류의 꺼진 세트에 남은 충돌 안내만 정리한다.
            // 모두 끄기에서 복원에 실패한 세트의 오류는 유지한다.
            let active_hosts = self.hosts.ids().ok();
            self.errors.retain(|key, _| {
                let host = self
                    .config
                    .sets
                    .iter()
                    .any(|s| s.id == *key && matches!(s.data, Data::Hosts { .. }));
                host != is_hosts
                    || if host {
                        active_hosts.as_ref().is_none_or(|ids| ids.contains(key))
                    } else {
                        self.journal.contains_key(key)
                    }
            });
        }
        result
    }

    pub fn disable_all(&mut self) -> Result<()> {
        self.owned.clear();
        self.selected_profile = None;
        self.choice = None;
        let ids: Vec<_> = self.journal.keys().cloned().collect();
        let proxy_failed = self.stop_proxies().is_err()
            || !self
                .proxies
                .pending(&self.path)
                .is_ok_and(|ips| ips.is_empty());
        let mut failed = 0;
        // 여러 Hosts 세트도 한 번의 인증으로 해제한다.
        let mut global_errors = Vec::new();
        if self.has_hosts_sets() || self.hosts.needs_recovery().unwrap_or(true) {
            if let Err(reason) = self
                .check_config()
                .and_then(|_| self.hosts.change(&self.config, None))
            {
                let recorded = self.hosts.ids().unwrap_or_default();
                if recorded.is_empty() {
                    global_errors.push(reason.clone());
                }
                for id in recorded {
                    self.errors.insert(id, reason.clone());
                    failed += 1;
                }
            } else {
                self.errors.retain(|id, _| self.journal.contains_key(id));
            }
        } else {
            // 최초 실행에서는 관리 구간만 확인하고 빈 복원 기록을 만들지 않는다.
            global_errors.extend(self.hosts.status(&self.config).err());
        }
        for id in ids {
            if self.switch(&id, false).is_err() {
                failed += 1;
            }
        }
        if proxy_failed {
            global_errors.push("VIP 회수 미확인 · 주소와 복구 기록을 확인하세요.".into());
        }
        if self.check_journal().is_err() {
            global_errors.push("환경변수 복원 기록을 확인하세요.".into());
        }
        if failed > 0 {
            global_errors.push(format!("{failed}개 세트 확인 필요"));
        }
        if global_errors.is_empty() {
            Ok(())
        } else {
            Err(global_errors.join(" · "))
        }
    }
}

#[cfg(test)]
mod tests;
