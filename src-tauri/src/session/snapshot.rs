use super::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_account: Option<String>,
    data_folder: String,
    migration_notice: Option<String>,
    selected_profile: Option<String>,
    profiles: Vec<crate::config::Profile>,
    pub(super) rows: Vec<serde_json::Value>,
    pub(super) journal_error: Option<String>,
    pub(super) hosts_error: Option<String>,
    pub(super) proxy_error: Option<String>,
    zsh: Option<zsh::LinkState>,
    zsh_error: Option<String>,
}

impl Snapshot {
    // 대시보드와 같은 단위로 센다. 한 세트에 경고가 여러 개여도 한 건이다.
    pub fn counts(&self) -> (usize, usize) {
        let mut active = 0;
        let mut issues = [&self.hosts_error, &self.proxy_error, &self.journal_error]
            .into_iter()
            .flatten()
            .count();
        if self.migration_notice.is_some()
            || self.zsh_error.is_some()
            || matches!(
                self.zsh,
                Some(
                    zsh::LinkState::Installing
                        | zsh::LinkState::Removing
                        | zsh::LinkState::Unstarted
                )
            )
        {
            issues += 1;
        }
        for row in &self.rows {
            let variables = row["data"]["variables"].as_array().into_iter().flatten();
            let mut keychain = false;
            let mut missing = false;
            for var in variables {
                if var["source"] == "keychain" {
                    keychain = true;
                    missing |= matches!(var["state"].as_str(), Some("missing" | "unknown"))
                        || matches!(
                            var["previous"]["state"].as_str(),
                            Some("missing" | "unknown")
                        );
                }
            }
            if row["attention"] == true || missing {
                issues += 1;
            } else if !keychain && row["enabled"] == true {
                active += 1;
            }
        }
        (active, issues)
    }
}

impl<E: Environment> Session<E> {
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
        let pending = crate::proxy::pending(&self.path, false);
        let mut orphan = pending.as_ref().cloned().unwrap_or_default();
        let recorded = hosts.is_err().then(|| self.hosts.ids().unwrap_or_default());
        for set in &self.config.sets {
            if matches!(set.data, Data::Proxy { .. }) {
                let issue = crate::proxy::Plan::new(set).ok().and_then(|plan| {
                    orphan.remove(&plan.ip);
                    pending.as_ref().ok()?.contains(&plan.ip).then(|| {
                        format!(
                            "VIP {} 확인 필요 · 상태를 확인한 뒤 복원을 재시도하세요.",
                            plan.ip
                        )
                    })
                });
                rows.push(serde_json::json!({
                    "id":set.id,"name":set.name,"kind":"proxy","data":set.data,
                    "enabled":false,"attention":issue.is_some(),"switchable":false,"editLocked":true,
                    "message":issue.as_deref().unwrap_or(crate::proxy::RETIRED)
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
                    "aliases":set.host_aliases()?.into_keys().collect::<Vec<_>>(),
                    "restoreOnQuit":set.restore_on_quit,
                    "enabled":enabled,"editLocked":edit_locked,"attention":issue.is_some() || (enabled && self.errors.contains_key(&set.id)),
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
                "restoreOnQuit":set.restore_on_quit,
                "enabled":active.is_some(),"attention":!issues.is_empty() || (active.is_some() && self.errors.contains_key(&set.id)),"message":message,
                "editLocked":active.is_some() || (!set.locked() && journal_error.is_some())
            }));
        }
        let interrupted = self.interrupted();
        if let Ok(Some(record)) = &interrupted {
            for row in &mut rows {
                let id = row["id"].as_str().unwrap();
                if record.affects(id) {
                    let step = if record.turning_on(id) {
                        "켜려던 세트"
                    } else {
                        "끄려던 세트"
                    };
                    let previous = row["message"].as_str().unwrap_or_default();
                    let status = if row["attention"] == true {
                        "적용 상태 미확인"
                    } else if row["enabled"] == true {
                        "현재 켜짐"
                    } else {
                        "현재 꺼짐"
                    };
                    row["message"] = format!(
                        "전환 중단 · {step} · {status}. 관련 세트를 확인한 뒤 필요하면 다시 켜세요. {previous}"
                    ).into();
                    row["attention"] = true.into();
                    row["editLocked"] = true.into();
                    row["interrupted"] = record.token.clone().into();
                }
            }
        }
        Ok(Snapshot {
            default_account: None,
            data_folder: {
                let root = self.path.parent().ok_or("설정 폴더 확인 실패")?;
                match root.strip_prefix(home) {
                    Ok(relative) => format!("~/{}/", relative.display()),
                    Err(_) => format!("{}/", root.display()),
                }
            },
            migration_notice: self.migration_notice.clone(),
            selected_profile: self.selected_profile.clone(),
            profiles: self.config.profiles.clone(),
            rows,
            // 세트가 없으면 경고를 표시할 행도 없다.
            journal_error: interrupted.err().or_else(|| {
                journal_error.filter(|_| {
                    !self
                        .config
                        .sets
                        .iter()
                        .any(|s| matches!(s.data, Data::Environment { .. }) && !s.locked())
                })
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_global_warnings_once_and_excludes_registered_keychain() {
        let mut s = Snapshot {
            default_account: None,
            profiles: vec![],
            data_folder: String::new(),
            migration_notice: None,
            selected_profile: None,
            rows: vec![],
            journal_error: Some("journal".into()),
            hosts_error: Some("hosts".into()),
            proxy_error: Some("proxy".into()),
            zsh: None,
            zsh_error: None,
        };
        assert_eq!(s.counts(), (0, 3));
        s.hosts_error = None;
        s.proxy_error = None;
        s.journal_error = None;
        let vault = |state: &str| {
            json!({"enabled":false, "attention":false,
            "data":{"kind":"environment","variables":[
                {"source":"keychain","state":"registered"},
                {"source":"keychain","state":state}
            ]}})
        };
        s.rows.push(vault("registered"));
        assert_eq!(s.counts(), (0, 0));
        s.rows
            .push(json!({"enabled":true,"attention":false,"data":{"kind":"hosts"}}));
        s.rows
            .push(json!({"enabled":true,"attention":true,"data":{"kind":"proxy"}}));
        s.rows.push(vault("missing"));
        s.rows.push(vault("unknown"));
        assert_eq!(s.counts(), (1, 3));
    }
}
