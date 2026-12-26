// 전환 확인 중에는 세션 잠금을 놓는다. 실제 계획은 Rust에만 두고 한 번만 소비한다.
use super::*;
use uuid::Uuid;

const CHANGED: &str = "전환 대상이나 설정이 바뀌었습니다. 다시 확인하세요.";
const REVIEW: &str = "전환이 완료되지 않았습니다. 설정 관리에서 해당 세트를 확인하세요.";
const IO: &str = "전환 기록을 확인하세요. switch-pending.json의 내용과 권한을 확인해야 합니다.";

#[derive(Serialize)]
pub struct Proposal {
    pub token: String,
    pub(super) on: String,
    pub(super) off: Vec<String>,
    pub(super) members: Vec<String>,
}

#[derive(PartialEq)]
pub(super) struct Baseline {
    pub session: String,
    pub empty: BTreeMap<String, bool>,
}
impl Baseline {
    pub fn matches(&self, key: &str, value: &Option<String>) -> bool {
        self.empty
            .get(key)
            .is_some_and(|empty| value.as_deref() == empty.then_some(""))
    }
}

#[derive(PartialEq)]
enum Guard {
    Hosts(String),
    Variables(Baseline),
    Proxy,
}

pub(super) enum Choice {
    Set(Plan),
    Profile(super::apply_profile::ProfilePlan),
}

#[derive(PartialEq)]
pub(super) struct Plan {
    on: String,
    off: Vec<String>,
    guard: Guard,
}

// 기존 recovery.json과 VIP 표식은 현재 소유권을 추적한다. 해제와 적용 사이의 중단은
// 이 별도 기록으로 알린다. 재시작 후 이 기록만으로 설정을 다시 쓰지 않는다.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Interrupted {
    pub token: String,
    pub on: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_on: Vec<String>,
    pub off: Vec<String>,
}

impl Interrupted {
    pub fn turning_on(&self, id: &str) -> bool {
        self.on == id || self.also_on.iter().any(|other| other == id)
    }
    pub fn affects(&self, id: &str) -> bool {
        self.turning_on(id) || self.off.iter().any(|old| old == id)
    }
}

impl<E: Environment> Session<E> {
    fn pending_path(&self) -> PathBuf {
        self.path.join("switch-pending.json")
    }

    pub(super) fn interrupted(&self) -> Result<Option<Interrupted>> {
        match crate::config::read_state(&self.pending_path()) {
            Ok(bytes) => {
                let record: Interrupted = serde_json::from_slice(&bytes).map_err(|_| IO)?;
                if (record.off.is_empty() && record.on.is_empty())
                    || (!record.on.is_empty() && self.find(&record.on).is_err())
                    || record.also_on.iter().any(|id| self.find(id).is_err())
                    || record.off.iter().any(|id| self.find(id).is_err())
                {
                    return Err(IO.into());
                }
                Ok(Some(record))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(IO.into()),
        }
    }

    pub(super) fn begin(&self, record: &Interrupted) -> Result<()> {
        let tmp = tempfile::NamedTempFile::new_in(&self.path).map_err(|_| IO)?;
        serde_json::to_writer(tmp.as_file(), record).map_err(|_| IO)?;
        tmp.as_file().sync_all().map_err(|_| IO)?;
        tmp.persist_noclobber(self.pending_path()).map_err(|_| IO)?;
        Ok(())
    }

    pub(super) fn check_interrupted(&self, expected: &Interrupted) -> Result<()> {
        if self.interrupted()?.as_ref() != Some(expected) {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    pub(super) fn finish(&self, record: &Interrupted) -> Result<()> {
        self.check_interrupted(record)?;
        fs::remove_file(self.pending_path()).map_err(|_| IO.into())
    }

    pub fn acknowledge(&self, token: &str) -> Result<()> {
        let record = self
            .interrupted()?
            .filter(|r| r.token == token)
            .ok_or(CHANGED)?;
        self.finish(&record)
    }

    fn plan(&self, id: &str) -> Result<Plan> {
        self.check_config()?;
        let set = self.find(id)?;
        if set.locked() {
            return Err("Keychain 항목은 전환할 수 없습니다.".into());
        }
        let (off, guard) = match set.data {
            Data::Hosts { .. } => {
                let (ids, hash) = self.hosts.conflicts(&self.config, set)?;
                (ids, Guard::Hosts(hash))
            }
            Data::Environment { .. } => {
                let (ids, base) = self.variable_conflicts(set)?;
                (ids, Guard::Variables(base))
            }
            Data::Proxy { .. } => (self.proxies.conflicts(&self.path, set)?, Guard::Proxy),
            Data::RetiredTcp { .. } => return Err("지원하지 않는 세트입니다.".into()),
        };
        Ok(Plan {
            on: id.into(),
            off,
            guard,
        })
    }

    pub(super) fn set_label(&self, id: &str) -> Result<String> {
        let set = self.find(id)?;
        let sets = &self.config.sets;
        if sets.iter().any(|s| s.id != id && s.name == set.name) {
            let position = sets.iter().position(|s| s.id == id).ok_or(CHANGED)? + 1;
            return Ok(format!("{} (목록 {position}번째)", set.name));
        }
        Ok(set.name.clone())
    }

    pub fn activate(&mut self, id: &str) -> Result<Option<Proposal>> {
        self.choice = None;
        let plan = self.plan(id).inspect_err(|reason| {
            if self.find(id).is_ok() {
                self.errors.insert(id.into(), reason.clone());
            }
        })?;
        if self
            .interrupted()?
            .is_some_and(|r| r.affects(id) || !plan.off.is_empty())
        {
            return Err(REVIEW.into());
        }
        if plan.off.is_empty() {
            self.switch(id, true)?;
            return Ok(None);
        }
        let token = Uuid::new_v4().to_string();
        let proposal = Proposal {
            token: token.clone(),
            on: self.set_label(id)?,
            members: vec![],
            off: plan
                .off
                .iter()
                .map(|old| self.set_label(old))
                .collect::<Result<_>>()?,
        };
        self.choice = Some((token, Choice::Set(plan)));
        Ok(Some(proposal))
    }

    pub fn cancel_choice(&mut self, token: &str) {
        self.choice.take_if(|(expected, _)| expected == token);
    }

    pub fn replace(&mut self, token: String) -> Result<()> {
        let (_, plan) = self
            .choice
            .take_if(|(expected, _)| *expected == token)
            .ok_or(CHANGED)?;
        let plan = match plan {
            Choice::Profile(p) => return self.confirm_profile(p),
            Choice::Set(p) => p,
        };
        let result = self.replace_set(token, &plan);
        if result.is_ok() {
            for id in plan.off {
                self.owned.remove(&id);
            }
        }
        result
    }

    fn replace_set(&mut self, token: String, plan: &Plan) -> Result<()> {
        if self.interrupted()?.is_some() || self.plan(&plan.on)? != *plan {
            return Err(CHANGED.into());
        }
        for id in plan.off.iter().chain([&plan.on]) {
            self.errors.remove(id);
        }
        if let Guard::Hosts(hash) = &plan.guard {
            // Hosts 단일 교체는 hosts-state.json이 쓰기 전후와 검증 상태를 함께 보존한다.
            return self.hosts.replace(&self.config, &plan.on, &plan.off, hash);
        }
        let record = Interrupted {
            token,
            on: plan.on.clone(),
            also_on: vec![],
            off: plan.off.clone(),
        };
        self.begin(&record)?;
        let mut attempted = Vec::new();
        let apply = (|| {
            for id in &plan.off {
                self.check_config()?;
                self.check_interrupted(&record)?;
                if matches!(plan.guard, Guard::Proxy) && !self.proxies.healthy(id) {
                    return Err(CHANGED.into());
                }
                attempted.push(id);
                self.switch_set(id, false)?;
            }
            self.check_config()?;
            self.check_interrupted(&record)?;
            match &plan.guard {
                Guard::Variables(base) => {
                    self.check_journal()?;
                    self.enable(&plan.on, Some(base))
                }
                Guard::Proxy => self.switch(&plan.on, true),
                Guard::Hosts(_) => unreachable!(),
            }
        })();
        if let Err(reason) = apply {
            for id in attempted.into_iter().rev() {
                if self.check_config().is_err() || self.interrupted()?.as_ref() != Some(&record) {
                    break;
                }
                match &plan.guard {
                    Guard::Variables(base) => {
                        let _ = self.reapply_variables(id, base);
                    }
                    Guard::Proxy
                        if !self.proxies.contains(id)
                            && self
                                .proxies
                                .conflicts(&self.path, self.find(id)?)
                                .is_ok_and(|ids| ids.is_empty()) =>
                    {
                        let _ = self.switch(id, true);
                    }
                    _ => {}
                }
            }
            if !self.plan(&plan.on).is_ok_and(|now| now == *plan) {
                return Err(format!("{reason} · {REVIEW}"));
            }
            self.finish(&record)?;
            return Err(format!("{reason} · 이전 세트 상태를 확인했습니다."));
        }
        self.check_config()?;
        match plan.guard {
            Guard::Variables(_) => {
                self.check_journal()?;
                self.verify_variables(&plan.on, &self.env.session()?)?;
            }
            Guard::Proxy if !self.proxies.healthy(&plan.on) => return Err(REVIEW.into()),
            _ => {}
        }
        self.finish(&record)
    }
}
