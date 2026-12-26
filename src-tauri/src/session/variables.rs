use super::replacement::Baseline;
use super::*;

pub(super) fn read_journal(dir: &std::path::Path) -> Result<Journal> {
    match crate::config::read_state(&dir.join("recovery.json")) {
        Ok(raw) => serde_json::from_slice(&raw)
            .map_err(|_| "복원 기록 손상 · 자동 변경을 중단했습니다.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Journal::new()),
        Err(_) => Err("복원 기록을 읽지 못했습니다.".into()),
    }
}

pub(super) fn check_variable_name(key: &str) -> Result<()> {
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

pub(super) fn plain_variables(set: &Set) -> Result<BTreeMap<String, String>> {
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
    pub fn plain_value(&self, id: &str, key: &str) -> Result<String> {
        self.check_config()?;
        self.find(id)?.plain_value(key).map(str::to_owned)
    }

    pub(super) fn persist(&self) -> Result<()> {
        let write = || -> std::io::Result<()> {
            let tmp = tempfile::NamedTempFile::new_in(&self.path)?;
            serde_json::to_writer(tmp.as_file(), &self.journal)?;
            tmp.as_file().sync_all()?;
            tmp.persist(self.path.join("recovery.json"))?;
            Ok(())
        };
        write().map_err(|_| "복원 기록 저장 실패 · 디스크 확인 후 다시 시도하세요.".into())
    }

    pub(super) fn check_journal(&self) -> Result<()> {
        if read_journal(&self.path)? != self.journal {
            return Err("복원 기록이 외부에서 변경됐습니다. 원본을 확인하세요.".into());
        }
        Ok(())
    }

    pub(super) fn verify_variables(&self, id: &str, session: &str) -> Result<()> {
        let records = self.journal.get(id).ok_or("적용 기록을 확인하세요.")?;
        if records.len() != plain_variables(self.find(id)?)?.len() {
            return Err("일부만 적용된 세트를 먼저 복원하세요.".into());
        }
        for (key, r) in records {
            if !r.confirmed
                || r.session != session
                || self.env.read(key)?.as_ref() != Some(&r.written)
            {
                return Err(format!(
                    "{key} · 미해결 기록이 있습니다. 상태를 확인하세요."
                ));
            }
        }
        Ok(())
    }

    pub(super) fn enable(&mut self, id: &str, expected: Option<&Baseline>) -> Result<()> {
        let session = self.env.session()?;
        if self.journal.contains_key(id) {
            return self.verify_variables(id, &session);
        }
        let vars = plain_variables(self.find(id)?)?;
        if expected.is_some_and(|e| e.session != session) {
            return Err("로그인 세션이 변경됐습니다.".into());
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
            if expected.is_some_and(|e| !e.matches(&key, &before)) {
                return Err(format!("{key} 외부 변경"));
            }
            plan.push((key, value, before));
        }
        for (key, value, before) in plan {
            if let Err(reason) = self.apply_one(id, &session, &key, &value, before) {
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

    fn apply_one(
        &mut self,
        id: &str,
        session: &str,
        key: &str,
        value: &str,
        before: Option<String>,
    ) -> Result<()> {
        let mut command_succeeded = false;
        let mut apply = || -> Result<()> {
            self.journal.entry(id.into()).or_default().insert(
                key.to_owned(),
                Record {
                    session: session.to_owned(),
                    empty: before.is_some(),
                    confirmed: false,
                    written: value.to_owned(),
                },
            );
            self.persist()?;
            if self.env.read(key)? != before {
                return Err(format!("{key} 외부 변경"));
            }
            self.env.write(key, Some(value))?;
            command_succeeded = true;
            if self.env.read(key)?.as_deref() != Some(value) {
                return Err(format!("{key} 적용 미확인"));
            }
            self.journal
                .get_mut(id)
                .unwrap()
                .get_mut(key)
                .unwrap()
                .confirmed = true;
            self.persist()
        };
        if let Err(reason) = apply() {
            // 명령 실패 시 쓰지 않은 키는 복원 대상에서 제외한다.
            if let Ok(now) = self.env.read(key) {
                if now == before {
                    self.remove(id, key);
                } else if command_succeeded && now.as_deref() == Some(value) {
                    // 첫 검증 조회만 실패했다면, 재조회로 소유가 확인된 키도 복원한다.
                    self.journal
                        .get_mut(id)
                        .unwrap()
                        .get_mut(key)
                        .unwrap()
                        .confirmed = true;
                }
            }
            return Err(reason);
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

    pub(super) fn restore(&mut self, id: &str) -> Result<()> {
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
        self.owned.remove(id);
        self.choice = None;
        Ok(())
    }
}

impl<E: Environment> Session<E> {
    pub(super) fn variable_conflicts(&self, set: &Set) -> Result<(Vec<String>, Baseline)> {
        self.check_journal()?;
        if self.journal.contains_key(&set.id) {
            return Err("이미 적용했거나 미해결 기록이 있습니다.".into());
        }
        let vars = plain_variables(set)?;
        let mut off = Vec::new();
        let mut base = Baseline {
            session: self.env.session()?,
            empty: BTreeMap::new(),
        };
        for (id, records) in &self.journal {
            if !records.keys().any(|key| vars.contains_key(key)) {
                continue;
            }
            self.verify_variables(id, &base.session)?;
            for (key, r) in records {
                base.empty.insert(key.clone(), r.empty);
            }
            off.push(id.clone());
        }
        for key in vars.keys() {
            if !base.empty.contains_key(key) {
                let value = self.env.read(key)?;
                if value.as_ref().is_some_and(|v| !v.is_empty()) {
                    return Err(format!("{key} · 기존 값 보호를 위해 덮어쓰지 않았습니다."));
                }
                base.empty.insert(key.clone(), value.is_some());
            }
        }
        Ok((off, base))
    }

    // 해제에 성공해 기록이 사라진 키만 되돌린다. 같은 세트에서 일부만 해제된 경우도 포함한다.
    pub(super) fn reapply_variables(&mut self, id: &str, base: &Baseline) -> Result<()> {
        if self.env.session()? != base.session {
            return Err("로그인 세션 변경".into());
        }
        for (key, value) in plain_variables(self.find(id)?)? {
            if self
                .journal
                .values()
                .any(|records| records.contains_key(&key))
            {
                continue;
            }
            let Ok(before) = self.env.read(&key) else {
                continue;
            };
            if !base.matches(&key, &before) {
                continue;
            }
            self.check_journal()?;
            if self
                .apply_one(id, &base.session, &key, &value, before)
                .is_err()
            {
                self.persist()?;
            }
        }
        Ok(())
    }
}
