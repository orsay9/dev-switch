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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    rows: Vec<serde_json::Value>,
    journal_error: Option<String>,
    hosts_error: Option<String>,
    proxy_error: Option<String>,
    zsh: Option<zsh::LinkState>,
    zsh_error: Option<String>,
}

pub struct Session<E> {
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

fn read_journal(dir: &std::path::Path) -> Result<Journal> {
    match crate::config::read_state(&dir.join("recovery.json")) {
        Ok(raw) => serde_json::from_slice(&raw)
            .map_err(|_| "복원 기록 손상 · 자동 변경을 중단했습니다.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Journal::new()),
        Err(_) => Err("복원 기록을 읽지 못했습니다.".into()),
    }
}

fn sensitive(key: &str, value: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    let name = upper.replace('_', "");
    let text = value.trim();
    let credentials = text.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '?', '#']).next().is_some_and(|host| {
            host.split_once('@')
                .is_some_and(|(user, _)| user.contains(':'))
        })
    });
    [
        "PRIVATEKEY",
        "ACCESSKEY",
        "AUTHORIZATION",
        "PASSPHRASE",
        "SIGNINGKEY",
    ]
    .iter()
    .any(|part| name.contains(part))
        || key.split('_').any(|part| part.eq_ignore_ascii_case("pwd"))
        || text
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer "))
        || (text.contains("-----BEGIN ") && text.contains("PRIVATE KEY-----"))
        || credentials
        || [
            "TOKEN",
            "SECRET",
            "PASSWORD",
            "PASSWD",
            "API_KEY",
            "APIKEY",
            "PRIVATE_KEY",
            "CREDENTIAL",
        ]
        .iter()
        .any(|s| upper.contains(s))
}
fn check_plain(set: &Set) -> Result<()> {
    if let Data::Environment { variables } = &set.data {
        if variables
            .iter()
            .any(|v| matches!(v,crate::config::Variable::Plain{key,value} if sensitive(key,value)))
        {
            return Err(
                "인증 정보로 보이는 항목입니다. 일반 변수 대신 Keychain을 사용하세요.".into(),
            );
        }
    }
    Ok(())
}

fn check_variable_name(key: &str) -> Result<()> {
    let upper = key.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "PATH"
            | "HOME"
            | "SHELL"
            | "USER"
            | "TMPDIR"
            | "ENV"
            | "BASH_ENV"
            | "ZDOTDIR"
            | "JAVA_TOOL_OPTIONS"
            | "JDK_JAVA_OPTIONS"
            | "_JAVA_OPTIONS"
            | "NODE_OPTIONS"
    ) || upper.starts_with("DYLD_")
    {
        return Err(format!(
            "{key} · 실행 환경을 변경하는 키는 지원하지 않습니다."
        ));
    }
    Ok(())
}

fn plain_variables(set: &Set) -> Result<BTreeMap<String, String>> {
    let mut vars = BTreeMap::new();
    for (key, variable) in set.variables()? {
        let crate::config::Variable::Plain { value, .. } = variable else {
            return Err("Mac 세션은 일반 환경변수만 지원합니다.".into());
        };
        check_variable_name(key)?;
        vars.insert(key.into(), value.clone());
    }
    Ok(vars)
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
                if ["recovery.json", "hosts-state.json"]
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

    fn persist(&self) -> Result<()> {
        let write = || -> std::io::Result<()> {
            let tmp = tempfile::NamedTempFile::new_in(&self.path)?;
            serde_json::to_writer(tmp.as_file(), &self.journal)?;
            tmp.as_file().sync_all()?;
            tmp.persist(self.path.join("recovery.json"))?;
            Ok(())
        };
        write().map_err(|_| "복원 기록 저장 실패 · 디스크 확인 후 다시 시도하세요.".into())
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
        self.config.move_set(&self.path.join("config.json"), id, to)
    }

    pub fn edit(&mut self, id: String, mut draft: Option<Set>) -> Result<()> {
        let mut next = self.config.clone();
        let old = if id.is_empty() {
            None
        } else {
            Some(self.find(&id)?)
        };
        if old.is_some_and(|set| matches!(set.data, Data::Environment { .. }) && !set.locked()) {
            self.check_journal()?;
        }
        secrets::prepare(old, &mut draft)?;
        if let Some(set) = &draft {
            if matches!(set.data, Data::Environment { .. }) {
                secrets::validate(set)?;
                check_plain(set)?;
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

    pub fn snapshot(&self, home: &std::path::Path) -> Result<Snapshot> {
        let (zsh, zsh_error) = match zsh::status(&self.path, home) {
            Ok(state) => (Some(state), None),
            Err(reason) => (None, Some(reason)),
        };
        let journal_error = self.check_journal().err();
        let session = if self.journal.is_empty() {
            None
        } else {
            self.env.session().ok()
        };
        let mut rows = Vec::new();
        let hosts = self.hosts.status(&self.config);
        let pending = self.proxies.pending(&self.path);
        let mut orphan = pending.as_ref().cloned().unwrap_or_default();
        let unhealthy: HashSet<_> = self
            .proxies
            .ids()
            .into_iter()
            .filter(|id| !self.proxies.healthy(id))
            .collect();
        let recorded = hosts.is_err().then(|| self.hosts.ids().unwrap_or_default());
        for set in &self.config.sets {
            if matches!(set.data, Data::Proxy { .. }) {
                let enabled = self.proxies.contains(&set.id);
                let plan = crate::proxy::Plan::new(set);
                let issue = if enabled && (!self.proxies.connected() || unhealthy.contains(&set.id))
                {
                    Some("VIP 변경 또는 중계 중단 · 해제를 재시도하세요.".to_owned())
                } else if let (Ok(plan), Ok(ips)) = (&plan, &pending) {
                    orphan.remove(&plan.ip);
                    ips.contains(&plan.ip).then(|| {
                        format!(
                            "VIP {} 확인 필요 · 주소 상태를 확인하고 모두 끄기를 재시도하세요.",
                            plan.ip
                        )
                    })
                } else {
                    None
                };
                let unsupported = plan.err();
                rows.push(serde_json::json!({
                    "id":set.id,"name":set.name,"kind":"proxy","data":set.data,
                    "enabled":enabled,"attention":issue.is_some(),"switchable":unsupported.is_none(),
                    "message":issue.or(unsupported).or_else(||self.errors.get(&set.id).cloned())
                }));
                continue;
            }
            if matches!(set.data, Data::RetiredTcp { .. }) {
                continue;
            }
            if matches!(set.data, Data::Hosts { .. }) {
                let (enabled, edit_locked, issue) = match &hosts {
                    Ok(status) => (
                        status.active.contains(&set.id),
                        status.protected.contains(&set.id),
                        status.conflicts.get(&set.id),
                    ),
                    Err(reason) => (
                        recorded.as_ref().is_some_and(|ids| ids.contains(&set.id)),
                        true,
                        Some(reason),
                    ),
                };
                rows.push(serde_json::json!({
                    "id":set.id,"name":set.name,"kind":"hosts","data":set.data,
                    "enabled":enabled,"editLocked":edit_locked,"attention":issue.is_some(),
                    "message":issue.or(self.errors.get(&set.id))
                }));
                continue;
            }
            let active = self.journal.get(&set.id);
            let mut issues = Vec::new();
            if let Some(reason) = journal_error.as_ref().filter(|_| !set.locked()) {
                issues.push(format!(
                    "{reason} · recovery.json 원본과 권한을 확인하세요."
                ));
            } else if let Some(records) = active {
                for (key, r) in records {
                    let reason = if session.as_ref() != Some(&r.session) {
                        "세션 불일치"
                    } else if !r.confirmed {
                        "쓰기 미확인"
                    } else {
                        match self.env.read(key) {
                            Ok(Some(value)) if value == r.written => continue,
                            Ok(_) => "외부 변경",
                            Err(_) => "조회 실패",
                        }
                    };
                    issues.push(format!("{key}: {reason}"));
                }
                if records.len() != plain_variables(set)?.len() {
                    issues.push("일부만 적용됨".into());
                }
            }
            if check_plain(set).is_err() {
                issues.push("숨긴 평문 항목이 있습니다. 적용 중이면 먼저 복원한 뒤 해당 행을 삭제하고 Keychain에 등록하세요.".into());
            }
            let message = if set.locked() && issues.is_empty() {
                Some("Keychain 관리 전용입니다. 일반 변수는 별도 세트에서 전환하세요.".into())
            } else if issues.is_empty() {
                self.errors.get(&set.id).cloned()
            } else {
                Some(format!(
                    "{} · 설정 관리에서 복원 상태를 확인하세요.",
                    issues.join(", ")
                ))
            };
            rows.push(serde_json::json!({
                "id":set.id,"name":set.name,"kind":"environment","data":self.view(set)?,
                "enabled":active.is_some(),"attention":!issues.is_empty(),"message":message,
                "editLocked":active.is_some() || (!set.locked() && journal_error.is_some())
            }));
        }
        Ok(Snapshot {
            rows,
            // 세트가 없으면 경고를 표시할 행도 없다.
            journal_error: journal_error.filter(|_| {
                !self
                    .config
                    .sets
                    .iter()
                    .any(|s| matches!(s.data, Data::Environment { .. }) && !s.locked())
            }),
            hosts_error: hosts.err().filter(|_| !self.has_hosts_sets()),
            proxy_error: pending.err().or_else(|| {
                (!orphan.is_empty()).then(|| {
                    format!(
                        "미해결 VIP {} · 주소와 원래 설정을 확인한 뒤 모두 끄기를 재시도하세요.",
                        orphan
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
            }),
            zsh,
            zsh_error,
        })
    }

    pub fn switch(&mut self, id: &str, target: bool) -> Result<()> {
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
            self.enable(id)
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

    fn check_journal(&self) -> Result<()> {
        if read_journal(&self.path)? != self.journal {
            return Err("복원 기록이 외부에서 변경됐습니다. 원본을 확인하세요.".into());
        }
        Ok(())
    }

    fn enable(&mut self, id: &str) -> Result<()> {
        check_plain(self.find(id)?)?;
        let session = self.env.session()?;
        let vars = plain_variables(self.find(id)?)?;
        if let Some(records) = self.journal.get(id) {
            let matches = records.len() == vars.len()
                && records.iter().all(|(key, r)| {
                    r.confirmed
                        && r.session == session
                        && self
                            .env
                            .read(key)
                            .is_ok_and(|v| v.as_ref() == Some(&r.written))
                });
            return if matches {
                Ok(())
            } else {
                Err("미해결 기록이 있습니다. 상태를 확인하세요.".into())
            };
        }
        let mut plan = Vec::new();
        for (key, value) in vars {
            if let Some((owner, _)) = self
                .journal
                .iter()
                .find(|(_, items)| items.contains_key(&key))
            {
                return Err(format!(
                    "{key} · ‘{}’을 먼저 꺼주세요.",
                    self.find(owner)?.name
                ));
            }
            let before = self.env.read(&key)?;
            if before.as_ref().is_some_and(|s| !s.is_empty()) {
                return Err(format!("{key} · 기존 값 보호를 위해 덮어쓰지 않았습니다."));
            }
            plan.push((key, value, before));
        }
        for (key, value, before) in plan {
            let mut command_succeeded = false;
            let mut apply = || -> Result<()> {
                self.journal.entry(id.into()).or_default().insert(
                    key.clone(),
                    Record {
                        session: session.clone(),
                        empty: before.is_some(),
                        confirmed: false,
                        written: value.clone(),
                    },
                );
                self.persist()?;
                if self.env.read(&key)? != before {
                    return Err(format!("{key} 외부 변경"));
                }
                self.env.write(&key, Some(&value))?;
                command_succeeded = true;
                if self.env.read(&key)?.as_ref() != Some(&value) {
                    return Err(format!("{key} 적용 미확인"));
                }
                self.journal
                    .get_mut(id)
                    .unwrap()
                    .get_mut(&key)
                    .unwrap()
                    .confirmed = true;
                self.persist()
            };
            if let Err(reason) = apply() {
                // 명령 실패 시 쓰지 않은 키는 복원 대상에서 제외한다.
                if let Ok(now) = self.env.read(&key) {
                    if now == before {
                        self.remove(id, &key);
                    } else if command_succeeded && now.as_ref() == Some(&value) {
                        // 첫 검증 조회만 실패했다면, 재조회로 소유가 확인된 키도 복원한다.
                        self.journal
                            .get_mut(id)
                            .unwrap()
                            .get_mut(&key)
                            .unwrap()
                            .confirmed = true;
                    }
                }
                let outcome = if self.restore(id).is_ok() && self.persist().is_ok() {
                    "이전 상태 확인 완료"
                } else {
                    "복원 확인 필요"
                };
                return Err(format!("{key} 적용 실패 · {reason} · {outcome}"));
            }
        }
        Ok(())
    }

    fn remove(&mut self, id: &str, key: &str) {
        if let Some(items) = self.journal.get_mut(id) {
            items.remove(key);
            if items.is_empty() {
                self.journal.remove(id);
            }
        }
    }

    fn restore(&mut self, id: &str) -> Result<()> {
        let Some(items) = self.journal.get(id).cloned() else {
            return Ok(());
        };
        let session = self.env.session()?;
        let saved = items.clone();
        let mut history_failed = false;
        for (key, r) in items.into_iter().rev() {
            if r.session != session || !r.confirmed {
                continue;
            }
            let before = r.empty.then(String::new);
            let Ok(now) = self.env.read(&key) else {
                continue;
            };
            if now.as_ref() != Some(&r.written) {
                continue;
            }
            if now != before && zsh::remember(&self.path, &key, &r).is_err() {
                // 셸 연동 오류 때문에 로그인 세션 복원까지 중단하지 않는다.
                history_failed = true;
            }
            // 연동 기록을 동기화하는 동안 다른 도구가 바꾼 값은 보호한다.
            if now != before && !self.env.read(&key).is_ok_and(|v| v == now) {
                continue;
            }
            if now == before
                || (self.env.write(&key, before.as_deref()).is_ok()
                    && self.env.read(&key).is_ok_and(|v| v == before))
            {
                self.remove(id, &key);
            }
        }
        if let Err(e) = self.persist() {
            self.journal.insert(id.into(), saved);
            return Err(e);
        }
        if self.journal.contains_key(id) {
            return Err("확인할 수 없는 항목은 변경하지 않았습니다.".into());
        }
        if history_failed {
            return Err("Mac 세션 복원 완료 · 새 탭 기록 오류로 Terminal을 재시작하세요.".into());
        }
        Ok(())
    }

    pub fn forget(&mut self, id: &str) -> Result<()> {
        self.check_config()?;
        self.check_journal()?;
        let session = self.env.session()?;
        let items = self.journal.get(id).ok_or("미해결 기록이 없습니다.")?;
        for (key, r) in items {
            if r.session == session
                && r.confirmed
                && self.env.read(key)?.as_ref() == Some(&r.written)
            {
                return Err("먼저 복원을 시도하세요.".into());
            }
        }
        zsh::forget(&self.path, items.keys().cloned())?;
        let saved = self.journal.remove(id).unwrap();
        if let Err(e) = self.persist() {
            self.journal.insert(id.into(), saved);
            return Err(e);
        }
        self.errors.remove(id);
        Ok(())
    }

    pub fn disable_all(&mut self) -> Result<()> {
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
