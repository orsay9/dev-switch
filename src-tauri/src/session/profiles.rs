use super::*;
use crate::config::Profile;

impl<E: Environment> Session<E> {
    // 설정을 저장한 다음에만 화면이 참조하는 세션을 교체한다.
    fn save_profiles(&mut self, next: Config) -> Result<()> {
        self.check_config()?;
        next.store(&self.path.join("config.json"))?;
        if let Some(selected) = &self.selected_profile {
            if let Some(p) = next.profiles.iter().find(|p| p.id == *selected) {
                self.owned.retain(|id| p.set_ids.contains(id));
            } else {
                self.owned.clear();
                self.selected_profile = None;
            }
        }
        self.config = next;
        self.choice = None;
        Ok(())
    }

    pub fn edit_profile(&mut self, id: &str, draft: Option<Profile>) -> Result<()> {
        let mut next = self.config.clone();
        match draft {
            Some(mut profile) => {
                for member in &profile.set_ids {
                    if matches!(self.find(member)?.data, Data::Proxy { .. })
                        && !self
                            .config
                            .profiles
                            .iter()
                            .any(|p| p.id == id && p.set_ids.contains(member))
                    {
                        return Err(crate::proxy::RETIRED.into());
                    }
                }
                profile.name = profile.name.trim().to_owned();
                if let Some(color) = &mut profile.color {
                    color.make_ascii_uppercase();
                }
                if id.is_empty() {
                    next.profiles.push(profile);
                } else {
                    if profile.id != id {
                        return Err("프로필 ID 변경 불가".into());
                    }
                    let original = next
                        .profiles
                        .iter_mut()
                        .find(|p| p.id == id)
                        .ok_or("프로필을 다시 선택하세요.")?;
                    *original = profile;
                }
            }
            None => {
                let index = next
                    .profiles
                    .iter()
                    .position(|p| p.id == id)
                    .ok_or("프로필을 다시 선택하세요.")?;
                next.profiles.remove(index);
            }
        }
        self.save_profiles(next)
    }

    pub fn move_profile(&mut self, id: &str, to: &str) -> Result<()> {
        let mut next = self.config.clone();
        let index = |id: &str| {
            next.profiles
                .iter()
                .position(|p| p.id == id)
                .ok_or("프로필 순서를 다시 확인하세요.")
        };
        let (from, to) = (index(id)?, index(to)?);
        let item = next.profiles.remove(from);
        next.profiles.insert(to, item);
        self.save_profiles(next)
    }
}
