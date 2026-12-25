use super::*;
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt},
    process::Command,
};

const BLOCK: &[u8] = include_bytes!("../startup-v1.zsh");

#[derive(Serialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum LinkState {
    Off,
    Legacy,
    Verified,
    Installing,
    Removing,
}

fn block(digest: &[u8; 32]) -> String {
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    include_str!("../startup.zsh").replace("__BRIDGE_SHA256__", &hex)
}

#[cfg(test)]
pub(crate) fn test_block(binary: &[u8]) -> String {
    block(&Sha256::digest(binary).into())
}
const MARK: &[u8] = b"DevSwitch zsh";
const BRIDGE: &str = "zsh-bridge";
const OWNER: &str = "zsh-install.json";
const PENDING: &str = "zsh-pending.json";
const HISTORY: &str = "zsh-history.json";
const CONFLICT: &str = "zsh 설치 기록 또는 관리 구간이 일치하지 않습니다. 파일을 보존했습니다. 사용 가이드의 ‘zsh 수동 복구’를 확인하세요.";
const BAD_BRIDGE: &str = "zsh 실행 파일이 없거나 권한·지문 확인에 실패했습니다. 사용 가이드의 ‘zsh 수동 복구’를 확인하세요.";
const IO_ERROR: &str = "zsh 연동 파일을 처리하지 못했습니다. 권한을 확인하세요.";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Owner {
    created: bool,
    digest: [u8; 32],
}

fn read_rc(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(m)
            if m.is_file()
                && m.nlink() == 1
                && m.mode() & 0o022 == 0
                && m.uid()
                    == fs::metadata(path.parent().unwrap())
                        .map_err(|_| IO_ERROR)?
                        .uid() =>
        {
            fs::read(path).map(Some).map_err(|_| IO_ERROR.into())
        }
        Ok(_) => Err(
            "일반 사용자 소유의 단일 .zshrc만 지원합니다. 링크와 공유 쓰기 권한을 확인하세요."
                .into(),
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(IO_ERROR.into()),
    }
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(IO_ERROR.into()),
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&crate::config::read_state(path).map_err(|_| CONFLICT)?)
        .map_err(|_| CONFLICT.into())
}

fn verify_bridge(dir: &Path, owner: &Owner) -> Result<()> {
    let path = dir.join(BRIDGE);
    if fs::symlink_metadata(&path).map_err(|_| BAD_BRIDGE)?.mode() & 0o7777 != 0o700
        || owner.digest
            != <[u8; 32]>::from(Sha256::digest(
                crate::config::read_state(&path).map_err(|_| BAD_BRIDGE)?,
            ))
    {
        return Err(BAD_BRIDGE.into());
    }
    Ok(())
}

struct Installed {
    owner: Owner,
    state: LinkState,
    range: std::ops::Range<usize>,
}

fn inspect(dir: &Path, rc: &[u8]) -> Result<Option<Installed>> {
    let count = rc.windows(MARK.len()).filter(|w| *w == MARK).count();
    if count == 0
        && !present(&dir.join(OWNER))?
        && !present(&dir.join(BRIDGE))?
        && !present(&dir.join(HISTORY))?
    {
        return Ok(None);
    }
    if count != 2 {
        return Err(CONFLICT.into());
    }
    let owner: Owner = read_json(&dir.join(OWNER))?;
    verify_bridge(dir, &owner)?;
    let current = block(&owner.digest);
    for (bytes, state) in [
        (current.as_bytes(), LinkState::Verified),
        (BLOCK, LinkState::Legacy),
    ] {
        if let Some(start) = rc.windows(bytes.len()).position(|w| w == bytes) {
            if start == 0 || rc[start - 1] == b'\n' {
                return Ok(Some(Installed {
                    owner,
                    state,
                    range: start..start + bytes.len(),
                }));
            }
        }
    }
    Err(CONFLICT.into())
}

pub fn status(dir: &Path, home: &Path) -> Result<LinkState> {
    if present(&dir.join(PENDING))? {
        let pending: Pending = read_json(&dir.join(PENDING))?;
        pending.validate(dir, &read_rc(&home.join(".zshrc"))?)?;
        return Ok(if pending.enable {
            LinkState::Installing
        } else {
            LinkState::Removing
        });
    }
    // 최초 동의 전에는 사용자 시작 파일을 읽지 않는다.
    if !present(&dir.join(OWNER))? && !present(&dir.join(BRIDGE))? {
        return if present(&dir.join(HISTORY))? {
            Err(CONFLICT.into())
        } else {
            Ok(LinkState::Off)
        };
    }
    let rc = read_rc(&home.join(".zshrc"))?;
    Ok(inspect(dir, rc.as_deref().unwrap_or_default())?.map_or(LinkState::Off, |i| i.state))
}

// 원본은 수정하지 않고 같은 디렉터리에서 교체한다. 기존 모드·ACL·확장 속성은 macOS cp -p로 보존한다.
fn replace(path: &Path, old: &Option<Vec<u8>>, new: &[u8], remove: bool) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|_| IO_ERROR)?;
    if old.is_some() {
        let result = Command::new("/bin/cp")
            .arg("-p")
            .arg(path)
            .arg(temp.path())
            .output()
            .map_err(|_| IO_ERROR)?;
        if !result.status.success() || !result.stderr.is_empty() {
            return Err(IO_ERROR.into());
        }
        temp.as_file().set_len(0).map_err(|_| IO_ERROR)?;
    }
    temp.write_all(new).map_err(|_| IO_ERROR)?;
    temp.as_file().sync_all().map_err(|_| IO_ERROR)?;
    if &read_rc(path)? != old {
        return Err(CONFLICT.into());
    }
    if remove {
        fs::remove_file(path).map_err(|_| IO_ERROR)?;
    } else if old.is_none() {
        temp.persist_noclobber(path).map_err(|_| IO_ERROR)?;
    } else {
        temp.persist(path).map_err(|_| IO_ERROR)?;
    }
    Ok(())
}

fn create(dir: &Path, name: &str, bytes: &[u8], mode: u32) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| IO_ERROR)?;
    file.write_all(bytes).map_err(|_| IO_ERROR)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|_| IO_ERROR)?;
    file.as_file().sync_all().map_err(|_| IO_ERROR)?;
    let path = dir.join(name);
    file.persist_noclobber(&path).map_err(|_| CONFLICT)?;
    Ok(())
}

type Hash = [u8; 32];

fn hash(bytes: &Option<Vec<u8>>) -> Option<Hash> {
    bytes.as_ref().map(|b| Sha256::digest(b).into())
}

fn history_hash(dir: &Path) -> Result<Option<Hash>> {
    let path = dir.join(HISTORY);
    if !present(&path)? {
        return Ok(None);
    }
    let bytes = crate::config::read_state(&path).map_err(|_| CONFLICT)?;
    serde_json::from_slice::<History>(&bytes).map_err(|_| CONFLICT)?;
    Ok(Some(Sha256::digest(bytes).into()))
}

// 시작 파일 원문은 저장하지 않는다. 파일 부재와 빈 파일도 구분한다.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Pending {
    enable: bool,
    owner: Owner,
    before: Option<Hash>,
    after: Option<Hash>,
    history: Option<Hash>,
}

impl Pending {
    fn validate(&self, dir: &Path, rc: &Option<Vec<u8>>) -> Result<()> {
        let current = hash(rc);
        if self.before == self.after
            || (current != self.before && current != self.after)
            || read_json::<Self>(&dir.join(PENDING))? != *self
        {
            return Err(CONFLICT.into());
        }
        let installed = if self.enable {
            current == self.after
        } else {
            current == self.before
        };
        let owner = present(&dir.join(OWNER))?;
        let bridge = present(&dir.join(BRIDGE))?;
        if (installed && !owner) || (owner && !bridge) {
            return Err(CONFLICT.into());
        }
        if owner && read_json::<Owner>(&dir.join(OWNER))? != self.owner {
            return Err(CONFLICT.into());
        }
        if bridge {
            verify_bridge(dir, &self.owner)?;
        }
        let history = history_hash(dir)?;
        if history != self.history && (self.enable || installed || history.is_some()) {
            return Err(CONFLICT.into());
        }
        Ok(())
    }

    fn finish(&self, dir: &Path, path: &Path, old: &Option<Vec<u8>>) -> Result<()> {
        self.validate(dir, old)?;
        if hash(old) == self.before {
            let mut bytes = old.clone().unwrap_or_default();
            if self.enable {
                if bytes.windows(MARK.len()).any(|w| w == MARK) {
                    return Err(CONFLICT.into());
                }
                if !present(&dir.join(BRIDGE))? {
                    let binary = executable()?;
                    if self.owner.digest != <Hash>::from(Sha256::digest(&binary)) {
                        return Err(BAD_BRIDGE.into());
                    }
                    create(dir, BRIDGE, &binary, 0o700)?;
                }
                if !present(&dir.join(OWNER))? {
                    create(
                        dir,
                        OWNER,
                        &serde_json::to_vec(&self.owner).map_err(|_| IO_ERROR)?,
                        0o600,
                    )?;
                }
                bytes.splice(..0, block(&self.owner.digest).bytes());
            } else {
                let installed = inspect(dir, &bytes)?.ok_or(CONFLICT)?;
                bytes.drain(installed.range);
            }
            let remove = !self.enable && self.owner.created && bytes.is_empty();
            if (!remove).then(|| <Hash>::from(Sha256::digest(&bytes))) != self.after {
                return Err(CONFLICT.into());
            }
            self.validate(dir, old)?;
            replace(path, old, &bytes, remove)?;
        }
        if !self.enable {
            for name in [HISTORY, OWNER, BRIDGE] {
                let file = dir.join(name);
                if present(&file)? {
                    let rc = read_rc(path)?;
                    if hash(&rc) != self.after {
                        return Err(CONFLICT.into());
                    }
                    self.validate(dir, &rc)?;
                    fs::remove_file(file).map_err(|_| IO_ERROR)?;
                }
            }
        }
        if hash(&read_rc(path)?) != self.after || read_json::<Self>(&dir.join(PENDING))? != *self {
            return Err(CONFLICT.into());
        }
        fs::remove_file(dir.join(PENDING)).map_err(|_| IO_ERROR.into())
    }
}

fn executable() -> Result<Vec<u8>> {
    fs::read(std::env::current_exe().map_err(|_| IO_ERROR)?).map_err(|_| IO_ERROR.into())
}

pub fn configure(dir: &Path, home: &Path, enable: bool) -> Result<()> {
    let path = home.join(".zshrc");
    let old = read_rc(&path)?;
    if present(&dir.join(PENDING))? {
        let pending: Pending = read_json(&dir.join(PENDING))?;
        if pending.enable != enable {
            return Err(CONFLICT.into());
        }
        return pending.finish(dir, &path, &old);
    }
    let mut bytes = old.clone().unwrap_or_default();
    let owner = match inspect(dir, &bytes)? {
        Some(i) if enable => {
            if i.state == LinkState::Legacy {
                bytes.splice(i.range, block(&i.owner.digest).bytes());
                replace(&path, &old, &bytes, false)?;
            }
            return Ok(());
        }
        Some(i) => {
            bytes.drain(i.range);
            i.owner
        }
        None if !enable => return Ok(()),
        None => {
            let owner = Owner {
                created: old.is_none(),
                digest: Sha256::digest(executable()?).into(),
            };
            bytes.splice(..0, block(&owner.digest).bytes());
            owner
        }
    };
    let after = (enable || !owner.created || !bytes.is_empty()).then_some(bytes);
    let pending = Pending {
        enable,
        owner,
        before: hash(&old),
        after: hash(&after),
        history: history_hash(dir)?,
    };
    create(
        dir,
        PENDING,
        &serde_json::to_vec(&pending).map_err(|_| IO_ERROR)?,
        0o600,
    )?;
    pending.finish(dir, &path, &old)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn preserve_user_bytes_mode_and_later_edits() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let rc = home.join(".zshrc");
        let original = b"# original\r\nexport EXAMPLE=local";
        fs::write(&rc, original).unwrap();
        fs::set_permissions(&rc, fs::Permissions::from_mode(0o640)).unwrap();
        configure(home, home, true).unwrap();
        configure(home, home, true).unwrap();
        assert_eq!(status(home, home).unwrap(), LinkState::Verified);
        assert_eq!(
            fs::read(&rc).unwrap(),
            [
                test_block(&fs::read(home.join(BRIDGE)).unwrap()).as_bytes(),
                original
            ]
            .concat()
        );
        fs::OpenOptions::new()
            .append(true)
            .open(&rc)
            .unwrap()
            .write_all(b"\n# external")
            .unwrap();
        configure(home, home, false).unwrap();
        assert_eq!(
            fs::read(&rc).unwrap(),
            [original.as_slice(), b"\n# external"].concat()
        );
        assert_eq!(fs::metadata(rc).unwrap().mode() & 0o777, 0o640);
    }

    #[test]
    fn refuse_duplicate_corrupt_or_linked_startup() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let rc = home.join(".zshrc");
        symlink(home.join("other"), &rc).unwrap();
        assert!(configure(home, home, true).is_err());
        fs::remove_file(&rc).unwrap();
        for bytes in [
            [BLOCK, BLOCK].concat(),
            b"# >>> DevSwitch zsh v1 >>>".to_vec(),
        ] {
            fs::write(&rc, &bytes).unwrap();
            assert!(configure(home, home, true).is_err());
            assert!(configure(home, home, false).is_err());
            assert_eq!(fs::read(&rc).unwrap(), bytes);
        }
    }

    #[test]
    fn legacy_upgrade_checks_binary_and_preserves_user_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let rc = home.join(".zshrc");
        configure(home, home, true).unwrap();
        fs::write(&rc, [BLOCK, b"# user"].concat()).unwrap();
        assert_eq!(status(home, home).unwrap(), LinkState::Legacy);
        configure(home, home, true).unwrap();
        assert_eq!(status(home, home).unwrap(), LinkState::Verified);
        assert!(fs::read(&rc).unwrap().ends_with(b"# user"));
        fs::write(home.join(BRIDGE), "changed").unwrap();
        assert!(status(home, home).is_err());
        assert!(configure(home, home, false).is_err());
        assert_eq!(fs::read(home.join(BRIDGE)).unwrap(), b"changed");
        fs::remove_file(home.join(BRIDGE)).unwrap();
        assert!(status(home, home).is_err());
        assert!(configure(home, home, true).is_err());
        assert!(configure(home, home, false).is_err());
    }

    fn interrupted(dir: &Path, enable: bool, step: usize) {
        let binary = if enable && step == 0 {
            executable().unwrap()
        } else {
            b"fake".to_vec()
        };
        let owner = Owner {
            created: true,
            digest: Sha256::digest(&binary).into(),
        };
        let rc = block(&owner.digest).into_bytes();
        let digest = Some(Sha256::digest(&rc).into());
        let history = serde_json::to_vec(&History::default()).unwrap();
        let pending = Pending {
            enable,
            owner,
            before: if enable { None } else { digest },
            after: if enable { digest } else { None },
            history: (!enable).then(|| Sha256::digest(&history).into()),
        };
        create(dir, PENDING, &serde_json::to_vec(&pending).unwrap(), 0o600).unwrap();
        if (enable && step >= 1) || (!enable && step < 4) {
            create(dir, BRIDGE, &binary, 0o700).unwrap();
        }
        if (enable && step >= 2) || (!enable && step < 3) {
            create(
                dir,
                OWNER,
                &serde_json::to_vec(&pending.owner).unwrap(),
                0o600,
            )
            .unwrap();
        }
        if (enable && step >= 3) || (!enable && step == 0) {
            fs::write(dir.join(".zshrc"), rc).unwrap();
        }
        if !enable && step < 2 {
            create(dir, HISTORY, &history, 0o600).unwrap();
        }
    }

    #[test]
    fn resume_each_interrupted_install_and_removal_step() {
        for enable in [true, false] {
            for step in 0..=if enable { 3 } else { 4 } {
                let temp = tempfile::tempdir().unwrap();
                let dir = temp.path();
                interrupted(dir, enable, step);
                assert_eq!(
                    status(dir, dir).unwrap(),
                    if enable {
                        LinkState::Installing
                    } else {
                        LinkState::Removing
                    }
                );
                assert!(configure(dir, dir, !enable).is_err());
                configure(dir, dir, enable).unwrap();
                assert_eq!(
                    status(dir, dir).unwrap(),
                    if enable {
                        LinkState::Verified
                    } else {
                        LinkState::Off
                    }
                );
                configure(dir, dir, false).unwrap();
                assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
            }
        }
    }

    #[test]
    fn retry_preserves_unexpected_files_and_edits() {
        for (enable, name) in [
            (true, ".zshrc"),
            (false, ".zshrc"),
            (false, HISTORY),
            (false, OWNER),
            (false, BRIDGE),
            (true, BRIDGE),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            interrupted(dir, enable, 1);
            fs::write(dir.join(name), b"external").unwrap();
            assert!(status(dir, dir).is_err());
            assert!(configure(dir, dir, enable).is_err());
            assert_eq!(fs::read(dir.join(name)).unwrap(), b"external");
            assert!(dir.join(PENDING).exists());
            assert!(dir.join(BRIDGE).exists());
        }
    }

    #[test]
    fn orphan_or_dangling_bridge_without_intent_requires_manual_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        interrupted(dir, false, 1);
        fs::remove_file(dir.join(PENDING)).unwrap();
        assert!(status(dir, dir).is_err());
        assert!(configure(dir, dir, false).is_err());
        assert!(dir.join(OWNER).exists() && dir.join(BRIDGE).exists());
        let other = tempfile::tempdir().unwrap();
        symlink(other.path().join("missing"), other.path().join(BRIDGE)).unwrap();
        assert!(status(other.path(), other.path()).is_err());
    }

    #[test]
    fn changed_managed_block_is_not_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        configure(home, home, true).unwrap();
        let path = home.join(".zshrc");
        let changed = fs::read_to_string(&path)
            .unwrap()
            .replace("emulate -L zsh", "# local edit");
        fs::write(&path, &changed).unwrap();
        assert!(configure(home, home, false).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), changed);
        assert!(home.join(BRIDGE).exists());
    }
}
