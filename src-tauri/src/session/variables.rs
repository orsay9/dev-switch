use super::*;

pub(super) fn read_journal(dir: &std::path::Path) -> Result<Journal> {
    match crate::config::read_state(&dir.join("recovery.json")) {
        Ok(raw) => serde_json::from_slice(&raw)
            .map_err(|_| "복원 기록 손상 · 자동 변경을 중단했습니다.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Journal::new()),
        Err(_) => Err("복원 기록을 읽지 못했습니다.".into()),
    }
}

pub(super) fn sensitive(key: &str, value: &str) -> bool {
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
pub(super) fn check_plain(set: &Set) -> Result<()> {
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

    pub(super) fn enable(&mut self, id: &str) -> Result<()> {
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
        Ok(())
    }
}
