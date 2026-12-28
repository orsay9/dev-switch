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
const VERIFY: &str = "Hosts 검증 미완료 · 파일 권한과 백업을 관리자와 확인한 뒤 메뉴 막대에서 ‘모두 끄기’를 다시 누르세요.";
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
#[derive(Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct State {
    current: Owned,
    #[serde(default)]
    verify: bool,
    // 미확인 변경만 교체 전 소유자·그룹·권한·ACL 지문을 보관한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permissions: Option<[u8; 32]>,
    // 전환 중 종료되더라도 쓰기 전후 두 상태를 구별한다.
    pending: Option<(Owned, String)>,
    // osascript 종료가 Perl 작성기의 종료를 보장하지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    writer: Option<(i32, String)>,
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

#[derive(PartialEq)]
pub struct Batch {
    pub before: BTreeSet<String>,
    after: BTreeSet<String>,
    hash: String,
}

impl Batch {
    pub fn removed(&self) -> impl Iterator<Item = &String> {
        self.before.difference(&self.after)
    }
}

enum Update<'a> {
    Switch(Option<(&'a str, bool)>),
    Batch(&'a Batch),
    Release(&'a BTreeSet<String>),
}

pub struct Hosts {
    pub auth: Authorization,
    path: PathBuf,
    record: PathBuf,
    #[cfg(test)]
    pub cancel: bool,
    #[cfg(test)]
    pub requests: std::cell::Cell<usize>,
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
            for name in set.host_aliases()?.into_keys() {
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
                crate::config::write_fixture(&p, b"127.0.0.1 localhost").map_err(|_| IO)?;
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
            #[cfg(test)]
            requests: Default::default(),
        })
    }
    fn load(&self) -> Result<State> {
        match crate::config::read_state(&self.record) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| IO.into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(_) => Err(IO.into()),
        }
    }
    fn save(&self, expected: &State, state: &State) -> Result<()> {
        let file =
            tempfile::NamedTempFile::new_in(self.record.parent().unwrap()).map_err(|_| IO)?;
        serde_json::to_writer(file.as_file(), state).map_err(|_| IO)?;
        file.as_file().sync_all().map_err(|_| IO)?;
        // 인증이나 검증 중 외부에서 바꾼 기록을 덮어쓰지 않는다.
        if self.load()? != *expected {
            return Err("Hosts 복원 기록이 외부에서 변경됐습니다. 원본을 확인하세요.".into());
        }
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
    fn inspect(&self) -> Result<(State, Vec<u8>)> {
        let state = self.load()?;
        let bytes = match self.read() {
            Err(_) if state.verify => return Err(VERIFY.into()),
            result => result?,
        };
        if let Some((pid, ref before)) = state.writer {
            let (_, after) = state.pending.as_ref().ok_or(IO)?;
            // 신호 0은 프로세스를 변경하지 않는다. 권한 거부도 종료 근거가 아니다.
            if pid <= 1
                || !state.verify
                || unsafe { libc::kill(pid, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
            {
                return Err("Hosts 응답 유실 · 작성기 종료 확인 후 복원을 재시도하세요.".into());
            }
            let hash = digest(&bytes);
            if hash != *before && hash != *after {
                return Err(DAMAGED.into());
            }
        }
        Ok((state, bytes))
    }
    pub fn ids(&self) -> Result<BTreeSet<String>> {
        Ok(self.load()?.recorded_ids())
    }
    #[cfg(any(test, not(feature = "smoke")))]
    pub fn validate_record(&self, config: &Config) -> Result<()> {
        let state = self.load()?;
        for item in std::iter::once(&state.current).chain(state.pending.as_ref().map(|(v, _)| v)) {
            let (block, _) = item.render(config)?;
            if (block.is_empty() && *item != Owned::default())
                || (!block.is_empty() && item.hash != digest(block.as_bytes()))
            {
                return Err(DAMAGED.into());
            }
        }
        Ok(())
    }
    pub fn needs_recovery(&self) -> Result<bool> {
        let state = self.load()?;
        Ok(state.verify || !state.current.ids.is_empty() || state.pending.is_some())
    }
    pub fn status(&self, config: &Config) -> Result<Status> {
        let (state, bytes) = self.inspect()?;
        let owned = state.observed(&bytes);
        let (range, names) = owned.locate(config, &bytes)?;
        if state.verify {
            return Err(VERIFY.into());
        }
        Ok(Status {
            active: owned.ids.clone(),
            protected: state.recorded_ids(),
            conflicts: manual_conflicts(&bytes, range, &names),
        })
    }
    pub fn change(&self, config: &Config, request: Option<(&str, bool)>) -> Result<()> {
        self.update(config, Update::Switch(request))
    }

    pub fn release(&self, config: &Config, ids: &BTreeSet<String>) -> Result<()> {
        self.update(config, Update::Release(ids))
    }

    pub fn batch(&self, config: &Config, wanted: &[String], release: &[String]) -> Result<Batch> {
        let (state, bytes) = self.inspect()?;
        if state.verify || state.pending.is_some() {
            return Err(VERIFY.into());
        }
        let (range, owners) = state.current.locate(config, &bytes)?;
        let before = state.current.ids.clone();
        let mut next = state.current;
        for id in release {
            next.ids.remove(id);
        }
        for id in wanted {
            let set = config.sets.iter().find(|s| s.id == *id).ok_or(DAMAGED)?;
            for name in set.host_aliases()?.keys() {
                if let Some(owner) = owners.get(name) {
                    next.ids.remove(&owner.id);
                }
            }
        }
        next.ids.extend(wanted.iter().cloned());
        if before.is_empty() {
            next.separator = !bytes.is_empty() && !bytes.ends_with(b"\n");
        }
        let (_, proposed) = next.render(config)?;
        for names in [&owners, &proposed] {
            if let Some(reason) = manual_conflicts(&bytes, range.clone(), names)
                .into_values()
                .next()
            {
                return Err(reason);
            }
        }
        Ok(Batch {
            before,
            after: next.ids,
            hash: digest(&bytes),
        })
    }

    pub fn conflicts(&self, config: &Config, set: &Set) -> Result<(Vec<String>, String)> {
        let batch = self.batch(config, std::slice::from_ref(&set.id), &[])?;
        Ok((batch.removed().cloned().collect(), batch.hash))
    }

    pub fn commit_batch(&self, config: &Config, batch: &Batch) -> Result<()> {
        self.update(config, Update::Batch(batch))
    }

    pub fn replace(&self, config: &Config, id: &str, off: &[String], hash: &str) -> Result<()> {
        let batch = self.batch(config, &[id.into()], &[])?;
        if batch.hash != hash || !batch.removed().eq(off.iter()) {
            return Err(DAMAGED.into());
        }
        self.commit_batch(config, &batch)
    }

    // 해제와 적용을 한 번의 관리 구간 교체로 처리한다.
    fn update(&self, config: &Config, request: Update<'_>) -> Result<()> {
        let (state, before) = self.inspect()?;
        let current = state.observed(&before).clone();
        let (mut range, _) = current.locate(config, &before)?;
        let mut next = current.clone();
        match request {
            Update::Batch(batch) => {
                if state.verify
                    || state.pending.is_some()
                    || digest(&before) != batch.hash
                    || current.ids != batch.before
                {
                    return Err("Hosts 상태가 바뀌었습니다. 다시 확인하세요.".into());
                }
                next.ids.clone_from(&batch.after);
            }
            Update::Switch(Some((id, true))) => {
                next.ids.insert(id.into());
            }
            Update::Switch(Some((id, false))) => {
                next.ids.remove(id);
            }
            Update::Switch(None) => next.ids.clear(),
            Update::Release(ids) => {
                // 교체 후 응답 유실 시 선택한 ID가 이미 없어도 권한과 백업 확인을 끝낸다.
                if !state.verify && state.pending.is_none() && current.ids.is_disjoint(ids) {
                    return Ok(());
                }
                next.ids.retain(|id| !ids.contains(id));
            }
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
        // 변경 여부와 관계없이 먼저 이전 권한과 백업 상태를 확인한다.
        if state.verify {
            self.verify(&before, state.permissions.as_ref())?;
            if self.read()? != before {
                return Err(VERIFY.into());
            }
        }
        if next == current {
            if !state.verify && state.pending.is_none() {
                return Ok(());
            }
            return self.save(
                &state,
                &State {
                    current,
                    ..State::default()
                },
            );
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
        let ticket = self.permissions()?;
        let (pid, permissions) = ticket;
        let pending = State {
            current: current.clone(),
            pending: Some((next.clone(), digest(&after))),
            writer: Some((pid, digest(&before))),
            // 교체 후 응답이나 최종 저장 전에 중단돼도 검증은 남아야 한다.
            verify: true,
            permissions: Some(permissions),
        };
        self.save(&state, &pending)?;
        let result = self.write(&before, range, &block, &ticket);
        if result.as_ref().err().map(String::as_str) == Some(writer::DISCONNECTED) {
            return result;
        }
        let observed = self.read()?;
        let applied = observed == after;
        if !applied && observed != before {
            return Err("Hosts 변경 결과 미확인 · 관리 구간과 외부 편집을 확인하세요.".into());
        }
        let verify = result.is_err();
        self.save(
            &pending,
            &State {
                current: if applied { next } else { current },
                pending: None,
                writer: None,
                verify,
                permissions: verify.then_some(permissions),
            },
        )?;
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
