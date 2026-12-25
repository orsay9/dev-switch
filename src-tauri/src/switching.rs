use crate::config::{Config, Data, Entries, Result, Set};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Trial {
    #[default]
    Normal,
    Failure,
    External,
}

#[derive(Serialize)]
pub struct Row<'a> {
    id: &'a str,
    name: &'a str,
    kind: &'static str,
    data: Option<&'a Data>,
    enabled: bool,
    attention: bool,
    message: Option<&'a String>,
}

struct Applied {
    written: Entries,
    before: BTreeMap<String, Option<String>>,
}

pub struct Demo {
    config: Config,
    path: PathBuf,
    values: Entries,
    active: BTreeMap<String, Applied>,
    errors: BTreeMap<String, String>,
}

impl Demo {
    pub fn open(path: PathBuf) -> Result<Self> {
        Ok(Self {
            config: Config::load(&path)?,
            path,
            values: Entries::new(),
            active: BTreeMap::new(),
            errors: BTreeMap::new(),
        })
    }

    pub fn rows(&self) -> Vec<Row<'_>> {
        self.config
            .sets
            .iter()
            .filter_map(|set| {
                Some(Row {
                    id: &set.id,
                    name: &set.name,
                    kind: match set.data {
                        Data::Proxy { .. } => "proxy",
                        Data::RetiredTcp { .. } => return None,
                        Data::Hosts { .. } => "hosts",
                        Data::Environment { .. } => "environment",
                    },
                    data: (!set.locked()).then_some(&set.data),
                    enabled: self.active.contains_key(&set.id),
                    attention: self.active.get(&set.id).is_some_and(|a| {
                        a.written.iter().any(|(k, v)| self.values.get(k) != Some(v))
                    }),
                    message: self.errors.get(&set.id),
                })
            })
            .collect()
    }

    fn find(&self, id: &str) -> Result<&Set> {
        self.config
            .sets
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| "세트를 다시 선택하세요.".into())
    }

    pub fn move_set(&mut self, id: &str, to: &str) -> Result<()> {
        self.config.move_set(&self.path, id, to)
    }

    pub fn edit(&mut self, id: String, draft: Option<Set>) -> Result<()> {
        let mut next = self.config.clone();
        if id.is_empty() {
            let new = draft.ok_or("추가할 세트가 없습니다.")?;
            if new.locked() {
                return Err("인증 정보는 데모에서 등록할 수 없습니다.".into());
            }
            next.sets.push(new);
        } else {
            let current = self.find(&id)?;
            if current.locked() {
                return Err("인증 정보 예시는 읽기 전용입니다.".into());
            }
            if let Some(new) = draft {
                if new.id != id || new.locked() {
                    return Err("세트 ID와 인증 유형은 변경할 수 없습니다.".into());
                }
                let item = next.sets.iter_mut().find(|s| s.id == id).unwrap();
                if self.active.contains_key(&id) {
                    if current.data != new.data {
                        return Err("내용을 변경하려면 먼저 꺼주세요.".into());
                    }
                    item.name = new.name;
                } else {
                    *item = new;
                }
            } else {
                if self.active.contains_key(&id) {
                    return Err("삭제하려면 먼저 꺼주세요.".into());
                }
                next.sets.retain(|s| s.id != id);
            }
        }
        let raw = std::fs::read_to_string(&self.path)
            .map_err(|_| "데모 설정을 다시 읽지 못했습니다. 파일을 확인하세요.")?;
        if Config::parse(&raw)? != self.config {
            return Err("데모 설정이 외부에서 변경됐습니다. 앱을 다시 시작하세요.".into());
        }
        next.store(&self.path)?;
        self.config = next;
        if !self.active.contains_key(&id) {
            self.errors.remove(&id);
        }
        Ok(())
    }

    pub fn switch(&mut self, id: &str, target: bool, trial: Trial) -> Result<()> {
        let set = self.find(id)?;
        if set.locked() {
            return Err("인증 정보 전달은 지원하지 않습니다.".into());
        }
        let result = if target {
            self.enable(id, trial)
        } else {
            self.restore(id)
        };
        // 이미 해제한 세트를 여전히 충돌 원인으로 안내하지 않는다.
        self.errors
            .retain(|owner, _| self.active.contains_key(owner) && owner != id);
        if let Err(reason) = &result {
            self.errors.insert(id.into(), reason.clone());
        }
        result
    }

    fn enable(&mut self, id: &str, trial: Trial) -> Result<()> {
        if let Some(old) = self.active.get(id) {
            return if old
                .written
                .iter()
                .all(|(k, v)| self.values.get(k) == Some(v))
            {
                Ok(())
            } else {
                Err("외부 변경이 있습니다. 데모를 재시작하세요.".into())
            };
        }
        let entries = self.find(id)?.entries()?;
        let mut routes = BTreeMap::new();
        for active in self.active.keys().map(String::as_str).chain([id]) {
            add_ip_route(&mut routes, &self.find(active)?.data)?;
        }
        for (other, applied) in &self.active {
            if let Some(key) = entries.keys().find(|k| {
                applied.written.contains_key(*k)
                    || k.starts_with("proxy:")
                        && applied.written.keys().any(|other| proxy_overlap(k, other))
            }) {
                return Err(format!(
                    "{} 사용 중 · ‘{}’을 먼저 꺼주세요.",
                    label(key),
                    self.find(other)?.name
                ));
            }
        }
        let mut applied = Applied {
            written: Entries::new(),
            before: BTreeMap::new(),
        };
        for (key, value) in entries {
            let previous = self.values.insert(key.clone(), value.clone());
            applied.before.insert(key.clone(), previous);
            applied.written.insert(key.clone(), value);
            // 데모 전용: 첫 항목을 쓴 직후 실패하거나 외부 변경을 재현한다.
            if !matches!(trial, Trial::Normal) {
                if matches!(trial, Trial::External) {
                    self.values.remove(&key);
                }
                self.active.insert(id.into(), applied);
                self.restore(id)?;
                return Err("모의 적용 실패 · 이전 상태로 복원했습니다.".into());
            }
        }
        self.active.insert(id.into(), applied);
        Ok(())
    }

    fn restore(&mut self, id: &str) -> Result<()> {
        let Some(applied) = self.active.get_mut(id) else {
            return Ok(());
        };
        // 외부에서 바뀐 항목만 미해결로 남기고, 다른 항목은 역순 복원한다.
        for (key, value) in std::mem::take(&mut applied.written).into_iter().rev() {
            if self.values.get(&key) != Some(&value) {
                applied.written.insert(key, value);
                continue;
            }
            match applied.before.remove(&key).unwrap() {
                Some(old) => {
                    self.values.insert(key, old);
                }
                None => {
                    self.values.remove(&key);
                }
            }
        }
        if let Some(key) = applied.written.keys().next() {
            return Err(format!(
                "{} 외부 변경 보존 · 데모를 재시작하세요.",
                label(key)
            ));
        }
        self.active.remove(id);
        Ok(())
    }

    pub fn disable_all(&mut self) -> Result<()> {
        self.errors
            .retain(|owner, _| self.active.contains_key(owner));
        let ids: Vec<_> = self.active.keys().cloned().collect();
        let mut failed = 0;
        for id in ids {
            if self.switch(&id, false, Trial::Normal).is_err() {
                failed += 1;
            }
        }
        if failed > 0 {
            return Err(format!("{failed}개 세트 확인 필요 · 목록을 확인하세요."));
        }
        Ok(())
    }
}

// Numeric, all-app rules only. Never guess a domain or widen an older scoped rule.
pub(crate) fn add_ip_route(
    routes: &mut BTreeMap<SocketAddr, SocketAddr>,
    data: &Data,
) -> Result<()> {
    let Data::Proxy {
        all_programs: true,
        vip,
        port,
        target,
        ..
    } = data
    else {
        return Ok(());
    };
    let Ok(ip) = vip.parse::<std::net::IpAddr>() else {
        return Ok(());
    };
    let source = SocketAddr::new(ip.to_canonical(), *port);
    let destination = SocketAddr::new(target.ip().to_canonical(), target.port());
    if source == destination
        || routes.contains_key(&destination)
        || routes.values().any(|dest| *dest == source)
    {
        return Err("다른 규칙의 대상으로 다시 연결하는 연쇄 전환은 지원하지 않습니다.".into());
    }
    if routes.contains_key(&source) {
        return Err("같은 원본 IP와 포트를 쓰는 규칙을 먼저 꺼주세요.".into());
    }
    routes.insert(source, destination);
    Ok(())
}

fn proxy_overlap(a: &str, b: &str) -> bool {
    fn split(s: &str) -> Option<(&str, &str)> {
        s.strip_prefix("proxy:")?.split_once(':')
    }
    matches!((split(a), split(b)), (Some((x, src)), Some((y, dst))) if src == dst && (x == "*" || y == "*"))
}

fn label(key: &str) -> &str {
    key.split_once(':').unwrap().1
}

#[cfg(test)]
mod tests;
