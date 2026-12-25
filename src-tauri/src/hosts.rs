// 시스템 파일 전체를 저장하거나 복원하지 않는다. 관리 구간만 소유한다.
use crate::config::{Config, Data, Result, Set};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;
pub(crate) mod writer;
pub use writer::Authorization;

const BEGIN: &str = "# BEGIN DEVSWITCH\n";
const END: &str = "# END DEVSWITCH\n";
const DAMAGED: &str = "Hosts 관리 구간 또는 소유 기록 불일치 · 원래 구간을 확인하세요.";
const IO: &str = "Hosts 복원 기록 오류 · 파일과 디스크를 확인하세요.";
const LIMIT: usize = 32768;

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[derive(Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Owned {
    ids: BTreeSet<String>,
    separator: bool,
    hash: String,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    current: Owned,
    #[serde(default)]
    verify: bool,
    // 인증 중 종료되더라도 쓰기 전후 두 상태를 구별한다.
    pending: Option<(Owned, String)>,
}

impl State {
    fn observed(&self, bytes: &[u8]) -> &Owned {
        match &self.pending {
            Some((next, hash)) if digest(bytes) == *hash => next,
            _ => &self.current,
        }
    }

    fn recorded_ids(self) -> BTreeSet<String> {
        let mut ids = self.current.ids;
        if let Some((pending, _)) = self.pending {
            ids.extend(pending.ids);
        }
        ids
    }
}

pub struct Status {
    pub active: BTreeSet<String>,
    // 중단된 전환은 실제로 관찰된 쪽과 관계없이 양쪽 정의를 보존한다.
    pub protected: BTreeSet<String>,
    pub conflicts: BTreeMap<String, String>,
}

pub struct Hosts {
    pub auth: Authorization,
    path: PathBuf,
    record: PathBuf,
    #[cfg(test)]
    pub cancel: bool,
}

fn marker(line: &[u8]) -> bool {
    // 일반 매핑은 문자열 변환과 공백 정규화를 건너뛴다.
    const TAG: &[u8] = b"DEVSWITCH";
    if !line.windows(TAG.len()).any(|w| w.eq_ignore_ascii_case(TAG)) {
        return false;
    }
    let normalized = String::from_utf8_lossy(line)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase();
    normalized.contains("BEGIN DEVSWITCH") || normalized.contains("END DEVSWITCH")
}

type Owners<'a> = BTreeMap<String, &'a Set>;

impl Owned {
    fn render<'a>(&self, config: &'a Config) -> Result<(String, Owners<'a>)> {
        let mut names = BTreeMap::new();
        let mut block = String::new();
        if self.ids.is_empty() {
            return Ok((block, names));
        }
        if self.separator {
            block.push('\n');
        }
        block.push_str(BEGIN);
        for id in &self.ids {
            let set = config.sets.iter().find(|s| s.id == *id).ok_or(DAMAGED)?;
            let Data::Hosts { content } = &set.data else {
                return Err(DAMAGED.into());
            };
            for key in set.entries()?.into_keys() {
                let name = &key[5..];
                if let Some(other) = names.insert(name.to_owned(), set) {
                    return Err(format!(
                        "{name} · ‘{}’와 ‘{}’ 충돌 · 켜진 세트를 먼저 꺼주세요.",
                        other.name, set.name
                    ));
                }
            }
            block.push_str(content);
            if !content.ends_with('\n') {
                block.push('\n');
            }
        }
        block.push_str(END);
        if block.len() > LIMIT {
            return Err("활성 Hosts 구간은 32 KiB까지 지원합니다.".into());
        }
        Ok((block, names))
    }

    fn locate<'a>(&self, config: &'a Config, bytes: &[u8]) -> Result<(Range<usize>, Owners<'a>)> {
        let mut offsets = Vec::new();
        let mut offset = 0;
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            if marker(line) {
                offsets.push(offset);
            }
            offset += line.len();
        }
        if self.ids.is_empty() {
            return if offsets.is_empty() && self == &Self::default() {
                Ok((offset..offset, Owners::new()))
            } else {
                Err(DAMAGED.into())
            };
        }
        let (block, names) = self.render(config)?;
        let [begin, end] = offsets.as_slice() else {
            return Err(DAMAGED.into());
        };
        let start = begin
            .checked_sub(usize::from(self.separator))
            .ok_or(DAMAGED)?;
        let range = start..end + END.len();
        if digest(block.as_bytes()) != self.hash
            || bytes.get(range.clone()) != Some(block.as_bytes())
        {
            return Err(DAMAGED.into());
        }
        Ok((range, names))
    }
}

fn manual_conflicts(
    bytes: &[u8],
    range: Range<usize>,
    names: &Owners<'_>,
) -> BTreeMap<String, String> {
    let mut conflicts = BTreeMap::new();
    if names.is_empty() {
        return conflicts;
    }
    for part in [&bytes[..range.start], &bytes[range.end..]] {
        for line in part.split(|b| *b == b'\n' || *b == b'\r') {
            let raw = String::from_utf8_lossy(line);
            for alias in raw.split('#').next().unwrap().split_whitespace().skip(1) {
                let key = alias.trim_end_matches('.').to_ascii_lowercase();
                if let Some(owner) = names.get(&key) {
                    conflicts
                        .entry(owner.id.clone())
                        .or_insert_with(|| format!("{key} · 기존 수동 Hosts 항목과 충돌합니다."));
                }
            }
        }
    }
    conflicts
}

impl Hosts {
    pub fn open(dir: &Path) -> Result<Self> {
        #[cfg(any(test, feature = "smoke"))]
        let path = {
            let p = dir.join("mock-hosts");
            if !p.try_exists().map_err(|_| IO)? {
                fs::write(&p, b"127.0.0.1 localhost").map_err(|_| IO)?;
            }
            p
        };
        #[cfg(not(any(test, feature = "smoke")))]
        let path = PathBuf::from("/private/etc/hosts");
        Ok(Self {
            auth: Authorization::default(),
            path,
            record: dir.join("hosts-state.json"),
            #[cfg(test)]
            cancel: false,
        })
    }
    fn load(&self) -> Result<State> {
        match crate::config::read_state(&self.record) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| IO.into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(_) => Err(IO.into()),
        }
    }
    fn save(&self, state: &State) -> Result<()> {
        let file =
            tempfile::NamedTempFile::new_in(self.record.parent().unwrap()).map_err(|_| IO)?;
        serde_json::to_writer(file.as_file(), state).map_err(|_| IO)?;
        file.as_file().sync_all().map_err(|_| IO)?;
        file.persist(&self.record).map_err(|_| IO)?;
        Ok(())
    }
    fn read(&self) -> Result<Vec<u8>> {
        let meta = fs::symlink_metadata(&self.path).map_err(|_| "Hosts 확인 실패")?;
        if !meta.is_file() || meta.len() > 8 * 1024 * 1024 {
            return Err("Hosts 파일 유형 또는 크기를 확인하세요.".into());
        }
        fs::read(&self.path).map_err(|_| "Hosts 읽기 실패".into())
    }
    pub fn ids(&self) -> Result<BTreeSet<String>> {
        Ok(self.load()?.recorded_ids())
    }
    pub fn status(&self, config: &Config) -> Result<Status> {
        let bytes = self.read()?;
        let state = self.load()?;
        let owned = state.observed(&bytes);
        let (range, names) = owned.locate(config, &bytes)?;
        if state.verify {
            return Err(
                "Hosts 확인 실패 · 권한과 백업을 확인한 뒤 모두 끄기를 재시도하세요.".into(),
            );
        }
        Ok(Status {
            active: owned.ids.clone(),
            protected: state.recorded_ids(),
            conflicts: manual_conflicts(&bytes, range, &names),
        })
    }
    pub fn change(&self, config: &Config, request: Option<(&str, bool)>) -> Result<()> {
        let before = self.read()?;
        let state = self.load()?;
        let current = state.observed(&before).clone();
        let verify = state.verify;
        let (mut range, _) = current.locate(config, &before)?;
        let mut next = current.clone();
        match request {
            Some((id, true)) => {
                next.ids.insert(id.into());
            }
            Some((id, false)) => {
                next.ids.remove(id);
            }
            None => next.ids.clear(),
        }
        if next.ids.is_empty() {
            // 뒤에 새 수동 항목이 생겼다면 두 사용자 줄을 붙이지 않는다.
            if current.separator && range.end < before.len() && before[range.end] != b'\n' {
                range.start += 1;
            }
            next = Owned::default();
        } else if current.ids.is_empty() {
            next.separator = !before.is_empty() && !before.ends_with(b"\n");
        }
        let (block, names) = next.render(config)?;
        if !block.is_empty() {
            next.hash = digest(block.as_bytes());
        }
        if let Some(reason) = manual_conflicts(&before, range.clone(), &names)
            .into_values()
            .next()
        {
            return Err(reason);
        }
        if next == current {
            return self.save(&State {
                current,
                pending: None,
                verify: false,
            });
        }
        let after = [
            &before[..range.start],
            block.as_bytes(),
            &before[range.end..],
        ]
        .concat();
        if after.len() > 8 * 1024 * 1024 {
            return Err("Hosts 파일이 너무 큽니다.".into());
        }
        self.save(&State {
            current: current.clone(),
            pending: Some((next.clone(), digest(&after))),
            verify,
        })?;
        let result = self.write(&before, range, &block);
        let observed = self.read()?;
        let applied = observed == after;
        if !applied && observed != before {
            return Err("Hosts 변경 결과 미확인 · 관리 구간과 외부 편집을 확인하세요.".into());
        }
        self.save(&State {
            current: if applied { next } else { current },
            pending: None,
            verify: if applied { result.is_err() } else { verify },
        })?;
        result?;
        if !applied {
            return Err("Hosts 쓰기 미확인 · 원본 유지".into());
        }
        Ok(())
    }
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(s, "{b:02x}").unwrap();
    }
    s
}
