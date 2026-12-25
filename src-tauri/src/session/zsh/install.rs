use super::*;
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    process::Command,
};

const BLOCK: &[u8] = include_bytes!("../startup-v1.zsh");

#[derive(Serialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum LinkState {
    Off,
    Legacy,
    Verified,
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
const CONFLICT: &str = "zsh 연동 파일 또는 관리 구간이 변경됐습니다. 덮어쓰지 않았습니다.";
const IO_ERROR: &str = "zsh 연동 파일을 처리하지 못했습니다. 권한을 확인하세요.";

#[derive(Serialize, Deserialize)]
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

fn inspect(dir: &Path, rc: &[u8]) -> Result<Option<(Owner, LinkState)>> {
    let count = rc.windows(MARK.len()).filter(|w| *w == MARK).count();
    let owner = dir.join(OWNER);
    let bridge = dir.join(BRIDGE);
    if count == 0
        && !owner.try_exists().map_err(|_| IO_ERROR)?
        && !bridge.try_exists().map_err(|_| IO_ERROR)?
    {
        return Ok(None);
    }
    if count != 2
        || !fs::symlink_metadata(&bridge)
            .is_ok_and(|m| m.is_file() && m.nlink() == 1 && m.mode() & 0o777 == 0o700)
    {
        return Err(CONFLICT.into());
    }
    let owner: Owner =
        serde_json::from_slice(&crate::config::read_state(&owner).map_err(|_| CONFLICT)?)
            .map_err(|_| CONFLICT)?;
    let current = block(&owner.digest);
    let state = if rc.windows(current.len()).any(|w| w == current.as_bytes()) {
        LinkState::Verified
    } else if rc.windows(BLOCK.len()).any(|w| w == BLOCK) {
        LinkState::Legacy
    } else {
        return Err(CONFLICT.into());
    };
    Ok(Some((owner, state)))
}

pub fn status(dir: &Path, home: &Path) -> Result<LinkState> {
    // 최초 동의 전에는 사용자 시작 파일을 읽지 않는다.
    if !dir.join(OWNER).try_exists().map_err(|_| IO_ERROR)?
        && !dir.join(BRIDGE).try_exists().map_err(|_| IO_ERROR)?
    {
        return Ok(LinkState::Off);
    }
    let rc = read_rc(&home.join(".zshrc"))?;
    Ok(inspect(dir, rc.as_deref().unwrap_or_default())?.map_or(LinkState::Off, |(_, state)| state))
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

fn create(dir: &Path, name: &str, bytes: &[u8], mode: u32) -> Result<PathBuf> {
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| IO_ERROR)?;
    file.write_all(bytes).map_err(|_| IO_ERROR)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|_| IO_ERROR)?;
    file.as_file().sync_all().map_err(|_| IO_ERROR)?;
    let path = dir.join(name);
    file.persist_noclobber(&path).map_err(|_| CONFLICT)?;
    Ok(path)
}

pub fn configure(dir: &Path, home: &Path, enable: bool) -> Result<()> {
    let path = home.join(".zshrc");
    let old = read_rc(&path)?;
    let bytes = old.as_deref().unwrap_or_default();
    let owner = inspect(dir, bytes)?;
    if !enable && owner.is_none() {
        return Ok(());
    }
    if let Some((owner, state)) = owner {
        let bridge = dir.join(BRIDGE);
        if owner.digest
            != <[u8; 32]>::from(Sha256::digest(
                crate::config::read_state(&bridge).map_err(|_| IO_ERROR)?,
            ))
        {
            return Err(CONFLICT.into());
        }
        let current = block(&owner.digest);
        let installed = if state == LinkState::Legacy {
            BLOCK
        } else {
            current.as_bytes()
        };
        let start = bytes
            .windows(installed.len())
            .position(|w| w == installed)
            .ok_or(CONFLICT)?;
        if start > 0 && bytes[start - 1] != b'\n' {
            return Err(CONFLICT.into());
        }
        let tail = &bytes[start + installed.len()..];
        if enable {
            if state == LinkState::Legacy {
                replace(
                    &path,
                    &old,
                    &[&bytes[..start], current.as_bytes(), tail].concat(),
                    false,
                )?;
            }
            return Ok(());
        }
        let clean = [&bytes[..start], tail].concat();
        replace(&path, &old, &clean, owner.created && clean.is_empty())?;
        fs::remove_file(bridge).map_err(|_| IO_ERROR)?;
        fs::remove_file(dir.join(OWNER)).map_err(|_| IO_ERROR)?;
        let history = dir.join("zsh-history.json");
        if history.is_file() {
            fs::remove_file(history).map_err(|_| IO_ERROR)?;
        }
    } else {
        if dir
            .join("zsh-history.json")
            .try_exists()
            .map_err(|_| IO_ERROR)?
        {
            return Err(CONFLICT.into());
        }
        let binary =
            fs::read(std::env::current_exe().map_err(|_| IO_ERROR)?).map_err(|_| IO_ERROR)?;
        let meta = Owner {
            created: old.is_none(),
            digest: Sha256::digest(&binary).into(),
        };
        let encoded = serde_json::to_vec(&meta).map_err(|_| IO_ERROR)?;
        let bridge = create(dir, BRIDGE, &binary, 0o700)?;
        let installed = (|| {
            let owner = create(dir, OWNER, &encoded, 0o600)?;
            let result = replace(
                &path,
                &old,
                &[block(&meta.digest).as_bytes(), bytes].concat(),
                false,
            );
            if result.is_err() {
                let _ = fs::remove_file(owner);
            }
            result
        })();
        if installed.is_err() {
            let _ = fs::remove_file(bridge);
        }
        installed?;
    }
    Ok(())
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
        assert!(configure(home, home, true).is_err());
        assert!(configure(home, home, false).is_err());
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
