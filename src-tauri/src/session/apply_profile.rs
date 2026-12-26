// 사용자 확인 전에는 관찰만 한다. 독립적으로 켠 세트는 충돌이 없으면 유지한다.
use super::{
    replacement::{Baseline, Choice, Interrupted},
    *,
};
use std::collections::BTreeSet;
use uuid::Uuid;

const STALE: &str = "프로필 전환 대상이 바뀌었습니다. 다시 확인하세요.";

#[derive(PartialEq)]
pub(super) struct ProfilePlan {
    id: String,
    target: bool,
    on: Vec<String>,
    off: Vec<String>,
    keep: Vec<String>,
    hosts: Option<crate::hosts::Batch>,
    base: Option<Baseline>,
}

impl<E: Environment> Session<E> {
    fn profile_plan(&self, id: &str, target: bool) -> Result<ProfilePlan> {
        self.check_config()?;
        self.check_journal()?;
        let profile = self
            .config
            .profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or(STALE)?;
        // 다른 창에서 프로필이 바뀌었다면 이전 화면의 끄기 요청을 적용하지 않는다.
        let wanted = if target {
            profile.set_ids.as_slice()
        } else if self.selected_profile.as_deref() == Some(id) {
            &[]
        } else {
            return Err(STALE.into());
        };
        let mut off: BTreeSet<_> = self
            .owned
            .iter()
            .filter(|old| !wanted.contains(old))
            .cloned()
            .collect();
        let mut on = Vec::new();
        let mut keep = Vec::new();
        let mut hosts = Vec::new();
        let mut base = None;
        for member in wanted {
            let set = self.find(member)?;
            let enabled = match set.data {
                Data::Hosts { .. } => {
                    hosts.push(member.clone());
                    continue;
                }
                Data::Environment { .. } if !set.locked() => {
                    if self.journal.contains_key(member) {
                        self.verify_variables(member, &self.env.session()?)?;
                        true
                    } else {
                        let (owners, values) = self.variable_conflicts(set)?;
                        off.extend(owners);
                        let saved = base.get_or_insert_with(|| Baseline {
                            session: values.session.clone(),
                            empty: BTreeMap::new(),
                        });
                        if saved.session != values.session {
                            return Err(STALE.into());
                        }
                        saved.empty.extend(values.empty);
                        false
                    }
                }
                Data::Proxy { .. } => {
                    if self.proxies.contains(member) {
                        if !self.proxies.verified_owner(&self.path, member)? {
                            return Err(STALE.into());
                        }
                        true
                    } else {
                        off.extend(self.proxies.conflicts(&self.path, set)?);
                        false
                    }
                }
                _ => return Err(STALE.into()),
            };
            if enabled {
                keep.push(member.clone());
            } else {
                on.push(member.clone());
            }
        }
        let mut release_hosts = Vec::new();
        for old in &off {
            match self.find(old)?.data {
                Data::Hosts { .. } => release_hosts.push(old.clone()),
                Data::Proxy { .. } => {
                    if !self.proxies.verified_owner(&self.path, old)? {
                        return Err(STALE.into());
                    }
                }
                Data::Environment { .. } => {
                    let session = self.env.session()?;
                    self.verify_variables(old, &session)?;
                    let saved = base.get_or_insert_with(|| Baseline {
                        session: session.clone(),
                        empty: BTreeMap::new(),
                    });
                    if saved.session != session {
                        return Err(STALE.into());
                    }
                    for (key, record) in &self.journal[old] {
                        saved.empty.insert(key.clone(), record.empty);
                    }
                }
                _ => return Err(STALE.into()),
            }
        }
        let hosts = if hosts.is_empty() && release_hosts.is_empty() {
            None
        } else {
            let batch = self.hosts.batch(&self.config, &hosts, &release_hosts)?;
            if release_hosts.iter().any(|id| !batch.before.contains(id)) {
                return Err(STALE.into());
            }
            off.extend(batch.removed().cloned());
            for member in hosts {
                if batch.before.contains(&member) {
                    keep.push(member);
                } else {
                    on.push(member);
                }
            }
            Some(batch)
        };
        Ok(ProfilePlan {
            id: id.into(),
            target,
            on,
            off: off.into_iter().collect(),
            keep,
            hosts,
            base,
        })
    }

    pub fn pending_profile(&self, token: &str) -> Option<&str> {
        match &self.choice {
            Some((key, Choice::Profile(plan))) if key == token => Some(&plan.id),
            _ => None,
        }
    }

    pub fn switch_profile(&mut self, id: &str, target: bool) -> Result<Option<Proposal>> {
        self.choice = None;
        if self.interrupted()?.is_some() {
            return Err("먼저 중단된 전환을 확인하세요.".into());
        }
        let plan = self.profile_plan(id, target)?;
        // 명시적 끄기는 프로필이 켠 항목만 해제한다. 다른 프로필로 교체할 때만 확인한다.
        if !target || plan.off.is_empty() {
            self.confirm_profile(plan)?;
            return Ok(None);
        }
        let token = Uuid::new_v4().to_string();
        let names = |ids: &[String]| {
            ids.iter()
                .map(|id| self.set_label(id))
                .collect::<Result<Vec<_>>>()
        };
        let proposal = Proposal {
            token: token.clone(),
            on: self
                .config
                .profiles
                .iter()
                .find(|p| p.id == id)
                .ok_or(STALE)?
                .name
                .clone(),
            members: names(&plan.on)?,
            off: names(&plan.off)?,
        };
        self.choice = Some((token, Choice::Profile(plan)));
        Ok(Some(proposal))
    }

    pub(super) fn confirm_profile(&mut self, plan: ProfilePlan) -> Result<()> {
        if self.interrupted()?.is_some() || self.profile_plan(&plan.id, plan.target)? != plan {
            return Err(STALE.into());
        }
        if !plan.on.is_empty() || !plan.off.is_empty() {
            self.apply_changes(&plan)?;
        }
        // 프로필이 켠 항목만 다음 전환에서 자동 해제할 수 있다.
        self.owned.retain(|id| plan.keep.contains(id));
        self.owned.extend(plan.on);
        self.selected_profile = plan.target.then_some(plan.id);
        Ok(())
    }

    fn apply_changes(&mut self, plan: &ProfilePlan) -> Result<()> {
        let log = Interrupted {
            token: Uuid::new_v4().to_string(),
            on: plan.on.first().cloned().unwrap_or_default(),
            also_on: plan.on.iter().skip(1).cloned().collect(),
            off: plan.off.clone(),
        };
        self.begin(&log)?;
        let mut released = Vec::new();
        let mut applied = Vec::new();
        for id in plan.on.iter().chain(&plan.off) {
            self.errors.remove(id);
        }
        let result: Result<()> = (|| {
            for id in &plan.off {
                self.check_interrupted(&log)?;
                self.check_config()?;
                if matches!(self.find(id)?.data, Data::Hosts { .. }) {
                    continue;
                }
                if matches!(self.find(id)?.data, Data::Proxy { .. })
                    && !self.proxies.verified_owner(&self.path, id)?
                {
                    return Err(STALE.into());
                }
                released.push(id);
                self.switch_set(id, false)?;
            }
            for id in &plan.on {
                self.check_interrupted(&log)?;
                self.check_config()?;
                match self.find(id)?.data {
                    Data::Hosts { .. } => continue,
                    Data::Environment { .. } => {
                        self.check_journal()?;
                        self.enable(id, plan.base.as_ref())?;
                    }
                    Data::Proxy { .. } => self.switch_set(id, true)?,
                    _ => return Err(STALE.into()),
                }
                applied.push(id);
            }
            self.check_interrupted(&log)?;
            self.check_config()?;
            self.check_journal()?;
            for id in plan.on.iter().chain(&plan.keep) {
                match self.find(id)?.data {
                    Data::Environment { .. } => self.verify_variables(id, &self.env.session()?)?,
                    Data::Proxy { .. } if !self.proxies.verified_owner(&self.path, id)? => {
                        return Err(STALE.into())
                    }
                    _ => {}
                }
            }
            // 마지막 단계에서만 Hosts 전체 변경분을 한 번에 반영한다.
            if let Some(batch) = &plan.hosts {
                self.hosts.commit_batch(&self.config, batch)?;
            }
            Ok(())
        })();
        if let Err(reason) = result {
            for id in applied.into_iter().rev() {
                self.check_interrupted(&log)?;
                self.check_config()?;
                if !matches!(self.find(id)?.data, Data::Proxy { .. })
                    || self.proxies.verified_owner(&self.path, id).unwrap_or(false)
                {
                    let _ = self.switch_set(id, false);
                }
            }
            for id in released.into_iter().rev() {
                self.check_interrupted(&log)?;
                self.check_config()?;
                match self.find(id)?.data {
                    Data::Environment { .. } => {
                        if let Some(base) = &plan.base {
                            let _ = self.reapply_variables(id, base);
                        }
                    }
                    Data::Proxy { .. }
                        if !self.proxies.contains(id)
                            && self
                                .proxies
                                .conflicts(&self.path, self.find(id)?)
                                .is_ok_and(|ids| ids.is_empty()) =>
                    {
                        let _ = self.switch_set(id, true);
                    }
                    _ => {}
                }
            }
            if !self
                .profile_plan(&plan.id, plan.target)
                .is_ok_and(|new| new == *plan)
            {
                return Err(format!(
                    "{reason} · 설정 관리에서 중단된 전환을 확인하세요."
                ));
            }
            self.finish(&log)?;
            return Err(format!("{reason} · 이전 세트 상태를 확인했습니다."));
        }
        self.finish(&log)
    }
}
