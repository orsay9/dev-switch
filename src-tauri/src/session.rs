mod apply_profile;
mod migration;
fn legacy_dir(path: &std::path::Path) -> bool {
    path.ends_with("app.devswitch.demo/session")
}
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

#[derive(Debug)]
pub enum QuitFailure {
    Vip(String),
    Restore(String),
}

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
    errors: BTreeMap<String, String>,
    _lock: File,
    _other_lock: Option<File>,
    migration_notice: Option<String>,
}

impl<E: Environment> Session<E> {
    pub fn configure_zsh(&self, home: &std::path::Path, enable: bool) -> Result<()> {
        if enable {
            if let Some(notice) = &self.migration_notice {
                if zsh::status(&self.path, home)? != zsh::LinkState::Installing {
                    return Err(notice.clone());
                }
            }
            self.check_config()?;
            self.check_journal()?;
        }
        zsh::configure(&self.path, home, enable)
    }
    #[cfg(test)]
    pub fn has_records(&self) -> bool {
        !crate::proxy::pending(&self.path, false).is_ok_and(|ips| ips.is_empty())
            || !self.journal.is_empty()
            || self.hosts.needs_recovery().unwrap_or(true)
    }
    #[cfg(any(test, feature = "smoke"))]
    pub fn open(path: PathBuf, env: E) -> Result<Self> {
        let lock = Self::lock(&path)?;
        Self::load(path, env, lock)
    }
    fn lock(path: &std::path::Path) -> Result<File> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

        // Even an empty Proxy marker exposes its VIP in the filename.
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(|_| "Mac 설정 폴더를 만들 수 없습니다.")?;
        let directory = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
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
            .read(true)
            .write(true)
            .mode(0o600)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path.join("lock"))
            .map_err(|_| "세션 잠금 실패")?;
        lock.try_lock()
            .map_err(|_| "다른 DevSwitch가 실행 중입니다. 한 앱만 실행하세요.")?;
        Ok(lock)
    }
    fn load(path: PathBuf, env: E, lock: File) -> Result<Self> {
        let pending = crate::proxy::pending(&path, false);
        let file = path.join("config.json");
        let config = match Config::read(&file) {
            Ok(config) => config,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if [
                    "recovery.json",
                    "hosts-state.json",
                    "switch-pending.json",
                    "zsh-bridge",
                    "zsh-install.json",
                    "zsh-pending.json",
                    "zsh-history.json",
                ]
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
            config,
            vault: secrets::Vault::default(),
            path,
            journal,
            env,
            errors: BTreeMap::new(),
            _lock: lock,
            _other_lock: None,
            migration_notice: None,
        })
    }

    fn find(&self, id: &str) -> Result<&Set> {
        self.config
            .sets
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| "세트를 다시 선택하세요.".into())
    }

    pub fn check_vips(&self, retry: bool) -> Result<()> {
        let pending = crate::proxy::pending(&self.path, retry)?;
        if pending.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "미해결 VIP {pending:?} · 주소 소유자와 상태를 확인하세요."
            ))
        }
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
        if old
            .into_iter()
            .chain(draft.as_ref())
            .any(|s| matches!(s.data, Data::Proxy { .. } | Data::RetiredTcp { .. }))
        {
            return Err(crate::proxy::RETIRED.into());
        }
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
            if draft.as_ref().is_none_or(|s| s.data != old.data) {
                let protected_host = matches!(old.data, Data::Hosts { .. })
                    && self.hosts.status(&self.config)?.protected.contains(&id);
                if self.journal.contains_key(&id) || protected_host {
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
        // 활성 세트의 이름만 바꿔도 아직 해결하지 못한 복원 경고는 유지한다.
        if !self.journal.contains_key(&id) && self.hosts.ids().is_ok_and(|ids| !ids.contains(&id)) {
            self.errors.remove(&id);
        }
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
        // 두 창에서 같은 켜기 요청이 와도 프로필이 켠 세트의 소유권은 유지한다.
        if !target {
            if result.is_ok() {
                self.owned.remove(id);
            } else if self.owned.contains(id) {
                self.reconcile_owned();
            }
        }
        result
    }

    // 일부만 복원됐다면 기록이 남은 세트만 다음 프로필의 해제 대상에 포함한다.
    // 수동으로 켠 세트는 추가하지 않고 Hosts 기록을 읽을 수 없으면 판단을 보류한다.
    fn reconcile_owned(&mut self) {
        let hosts = self.hosts.ids().ok();
        self.owned.retain(|id| {
            self.journal.contains_key(id)
                || hosts.as_ref().map_or_else(
                    || {
                        self.config
                            .sets
                            .iter()
                            .any(|s| s.id == *id && matches!(s.data, Data::Hosts { .. }))
                    },
                    |ids| ids.contains(id),
                )
        });
        if self.owned.is_empty() {
            self.selected_profile = None;
        }
    }

    fn switch_set(&mut self, id: &str, target: bool) -> Result<()> {
        self.choice = None;
        if matches!(self.find(id)?.data, Data::Proxy { .. }) {
            return if target {
                Err(crate::proxy::RETIRED.into())
            } else {
                crate::proxy::retry(&self.path, self.find(id)?)
            };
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

    pub fn prepare_quit(&mut self, acknowledge_vip: bool) -> std::result::Result<(), QuitFailure> {
        if !acknowledge_vip {
            self.check_vips(false).map_err(QuitFailure::Vip)?;
        }
        self.restore_on_quit().map_err(QuitFailure::Restore)
    }

    fn restore_on_quit(&mut self) -> Result<()> {
        let mut hosts = std::collections::BTreeSet::new();
        let mut variables = Vec::new();
        for set in self.config.sets.iter().filter(|s| s.restore_on_quit) {
            match set.data {
                Data::Hosts { .. } => {
                    hosts.insert(set.id.clone());
                }
                Data::Environment { .. } if !set.locked() => variables.push(set.id.clone()),
                _ => return Err("종료 시 복원 대상을 확인하세요.".into()),
            }
        }
        if hosts.is_empty() && variables.is_empty() {
            return Ok(());
        }
        self.check_config()?;
        if let Some(record) = self.interrupted()? {
            if hosts.iter().chain(&variables).any(|id| record.affects(id)) {
                return Err("선택한 세트의 중단된 전환을 먼저 확인하세요.".into());
            }
        }
        self.choice = None;
        let mut errors = Vec::new();
        if !hosts.is_empty() {
            match self.hosts.release(&self.config, &hosts) {
                Ok(()) => {
                    for id in &hosts {
                        self.owned.remove(id);
                        self.errors.remove(id);
                    }
                }
                Err(reason) => {
                    for id in &hosts {
                        self.errors.insert(id.clone(), reason.clone());
                    }
                    errors.push(format!("Hosts · {reason}"));
                }
            }
        }
        if !variables.is_empty() {
            if let Err(reason) = self.check_journal() {
                errors.push(reason);
            } else {
                for id in variables {
                    if self.journal.contains_key(&id) {
                        if let Err(reason) = self.switch(&id, false) {
                            errors
                                .push(format!("{} · {reason}", self.set_label(&id).unwrap_or(id)));
                        }
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            self.reconcile_owned();
            Err(errors.join(" · "))
        }
    }

    pub fn disable_all(&mut self) -> Result<()> {
        self.choice = None;
        let ids: Vec<_> = self.journal.keys().cloned().collect();
        let proxy_error = self.check_vips(true).err();
        let mut failed = 0;
        // 여러 Hosts 세트도 한 번의 인증으로 해제한다.
        let mut global_errors = Vec::new();
        if self.has_hosts_sets() || self.hosts.needs_recovery().unwrap_or(true) {
            if let Err(reason) = self
                .check_config()
                .and_then(|_| self.hosts.change(&self.config, None))
            {
                let recorded = self.hosts.ids().unwrap_or_default();
                global_errors.push(format!("Hosts · {reason}"));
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
            if let Err(reason) = self.switch(&id, false) {
                global_errors.push(format!("{} · {reason}", self.set_label(&id).unwrap_or(id)));
                failed += 1;
            }
        }
        global_errors.extend(proxy_error);
        match self.interrupted() {
            Ok(Some(_)) => global_errors.push("중단된 전환을 설정 관리에서 확인하세요.".into()),
            Err(reason) => global_errors.push(reason),
            Ok(None) => {}
        }
        if self.check_journal().is_err() {
            global_errors.push("환경변수 복원 기록을 확인하세요.".into());
        }
        if failed > 0 {
            global_errors.push(format!("{failed}개 세트 확인 필요"));
        }
        self.reconcile_owned();
        if global_errors.is_empty() {
            Ok(())
        } else {
            Err(global_errors.join(" · "))
        }
    }
}

#[cfg(test)]
mod tests;
