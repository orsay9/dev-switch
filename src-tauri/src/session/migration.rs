// 앱이 소유한 session 두 개만 교환한다. 잠금도 원래 디렉터리와 함께 이동한다.
#![cfg(any(test, not(feature = "smoke")))]
use super::*;
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::Path,
};
const OLD: &str = "app.devswitch.demo";
const NEW: &str = "io.github.orsay9.devswitch";
const RECORD: &str = "session-migration.json";
const CONFLICT:&str="두 세션 또는 이전 기록이 일치하지 않습니다. 앱을 종료하고 두 폴더를 별도로 보관한 뒤 원본을 확인하세요. 자동으로 병합하지 않습니다.";
const UNSAFE: &str = "설정 폴더의 소유자, 권한, 링크와 파일을 확인하세요. 이전을 중단했습니다.";

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
enum Phase {
    Moving([u8; 32]),
    Complete,
}

fn directory(path: &Path, private: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if meta.is_dir()
                && meta.uid() == unsafe { libc::geteuid() }
                && meta.mode() & (if private { 0o077 } else { 0o022 }) == 0 =>
        {
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(UNSAFE.into()),
    }
}

fn read_phase(root: &Path) -> Result<Option<Phase>> {
    match crate::config::read_state(&root.join(RECORD)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| CONFLICT.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(UNSAFE.into()),
    }
}

fn phase(root: &Path, expected: Option<&Phase>, next: &Phase) -> Result<()> {
    let file = tempfile::NamedTempFile::new_in(root).map_err(|_| UNSAFE)?;
    serde_json::to_writer(file.as_file(), next).map_err(|_| UNSAFE)?;
    file.as_file().sync_all().map_err(|_| UNSAFE)?;
    if read_phase(root)?.as_ref() != expected {
        return Err(CONFLICT.into());
    }
    if expected.is_some() {
        file.persist(root.join(RECORD)).map_err(|_| UNSAFE)?;
    } else {
        file.persist_noclobber(root.join(RECORD))
            .map_err(|_| UNSAFE)?;
    }
    File::open(root)
        .and_then(|f| f.sync_all())
        .map_err(|_| UNSAFE)?;
    Ok(())
}

fn contents(path: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(path).map_err(|_| UNSAFE)? {
        let name = entry
            .map_err(|_| UNSAFE)?
            .file_name()
            .into_string()
            .map_err(|_| UNSAFE)?;
        if name != "lock" {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn fingerprint(path: &Path) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    for name in contents(path)? {
        let file = path.join(&name);
        let meta = fs::symlink_metadata(&file).map_err(|_| UNSAFE)?;
        let marker = name.starts_with("vip-") && name.ends_with(".pending");
        let known = matches!(
            name.as_str(),
            "config.json" | "recovery.json" | "hosts-state.json" | "switch-pending.json"
        ) || cfg!(test) && (name == "mock-hosts" || name.starts_with("mock-vip-"));
        if marker {
            if meta.len() != 0 {
                return Err(UNSAFE.into());
            }
        } else if !known || (meta.mode() & 0o077 != 0 && !name.starts_with("mock-")) {
            return Err(UNSAFE.into());
        }
        let bytes = crate::config::read_state(&file).map_err(|_| UNSAFE)?;
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(meta.mode().to_be_bytes());
        hash.update(Sha256::digest(bytes));
    }
    crate::proxy::pending(path, false)?;
    Ok(hash.finalize().into())
}

fn swap(a: &Path, b: &Path) -> Result<()> {
    let left = CString::new(a.as_os_str().as_bytes()).map_err(|_| UNSAFE)?;
    let right = CString::new(b.as_os_str().as_bytes()).map_err(|_| UNSAFE)?;
    // SAFETY: 경로가 호출 종료까지 유효하다. 복사 후 삭제로 대체하지 않는다.
    if unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            left.as_ptr(),
            libc::AT_FDCWD,
            right.as_ptr(),
            libc::RENAME_SWAP,
        )
    } != 0
    {
        return Err("세션 폴더 교환 실패 · 두 폴더를 보존하고 앱을 다시 시작하세요.".into());
    }
    for path in [a, b] {
        File::open(path.parent().ok_or(UNSAFE)?)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| UNSAFE)?;
    }
    Ok(())
}

impl<E: Environment> Session<E> {
    pub fn open_app(root: &Path, home: &Path, env: E) -> Result<Self> {
        let base = home.join("Library/Application Support");
        if root != base.join(NEW) {
            return Err(UNSAFE.into());
        }
        Self::choose(&base,home,env).map_err(|reason|format!("{reason} · ~/Library/Application Support/ 아래 {OLD}/session 및 {NEW}/session 확인"))
    }

    fn checked_lock(dir: &Path) -> Result<File> {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("lock");
        let valid = |m: &fs::Metadata| {
            m.is_file() && m.nlink() == 1 && m.len() == 0 && m.uid() == unsafe { libc::geteuid() }
        };
        match fs::symlink_metadata(&path) {
            Ok(m) if valid(&m) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(UNSAFE.into()),
        }
        let lock = Self::lock(dir)?;
        let check = || {
            let meta = lock.metadata().map_err(|_| UNSAFE)?;
            let current = fs::symlink_metadata(&path).map_err(|_| UNSAFE)?;
            if !valid(&meta)
                || !valid(&current)
                || meta.dev() != current.dev()
                || meta.ino() != current.ino()
            {
                return Err(UNSAFE);
            }
            Ok(meta.mode() & 0o7777)
        };
        // v0.2.1은 umask 0002에서 빈 lock을 0664로 만들었다.
        // 검증된 구 폴더에서 잠근 파일 자체만 제한하고 경로와 권한을 다시 확인한다.
        let mode = check()?;
        if legacy_dir(dir) && mode == 0o664 {
            lock.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|_| UNSAFE)?;
            if check()? != 0o600 {
                return Err(UNSAFE.into());
            }
        } else if mode & 0o022 != 0 {
            return Err(UNSAFE.into());
        }
        Ok(lock)
    }

    fn choose(base: &Path, home: &Path, env: E) -> Result<Self> {
        let root = base.join(NEW);
        let old_root = base.join(OLD);
        let old = old_root.join("session");
        let new = root.join("session");
        for dir in [home, &home.join("Library"), base, &old_root, &root] {
            directory(dir, false)?;
        }
        let has_old = directory(&old, true)?;
        let has_new = directory(&new, true)?;
        let old_lock = has_old.then(|| Self::checked_lock(&old)).transpose()?;
        if !has_new && read_phase(&root)?.is_some() {
            return Err(CONFLICT.into());
        }
        if !root.try_exists().map_err(|_| UNSAFE)? {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&root)
                .map_err(|_| UNSAFE)?;
        }
        let new_lock = Self::checked_lock(&new)?;
        if has_old != directory(&old, true)? || !directory(&new, true)? {
            return Err(CONFLICT.into());
        }
        let record = read_phase(&root)?;
        let old_files = if has_old { contents(&old)? } else { Vec::new() };
        // 이전 완료 후 Finder가 만든 파일은 열거나 이동하지 않는다.
        let metadata_only = record == Some(Phase::Complete)
            && old_files == [".DS_Store"]
            && fs::symlink_metadata(old.join(".DS_Store")).is_ok_and(|m| {
                m.is_file() && m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() }
            });
        let old_data = !old_files.is_empty() && !metadata_only;
        let new_data = !contents(&new)?.is_empty();
        if old_data && new_data {
            return Err(CONFLICT.into());
        }
        if !old_data {
            if new_data
                && !new.join("config.json").try_exists().map_err(|_| UNSAFE)?
                && crate::proxy::pending(&new, false)?.is_empty()
            {
                return Err(CONFLICT.into());
            }
            match &record {
                Some(Phase::Moving(hash)) => {
                    if !has_old
                        || !new_data
                        || !zsh::detached(&new, home)?
                        || fingerprint(&new)? != *hash
                    {
                        return Err(CONFLICT.into());
                    }
                    phase(&root, record.as_ref(), &Phase::Complete)?;
                }
                Some(Phase::Complete) if !new_data => return Err(CONFLICT.into()),
                _ => {}
            }
            let mut session = Self::load(new, env, new_lock)?;
            session._other_lock = old_lock;
            return Ok(session);
        }
        if record == Some(Phase::Complete) {
            return Err(CONFLICT.into());
        }
        if !old.join("config.json").try_exists().map_err(|_| UNSAFE)?
            && crate::proxy::pending(&old, false)?.is_empty()
        {
            return Err(CONFLICT.into());
        }
        let mut session = Self::load(old.clone(), env, old_lock.ok_or(UNSAFE)?)?;
        session._other_lock = Some(new_lock);
        if record.is_none() {
            match zsh::detached(&old, home) {
                Ok(true) => {}
                Ok(false) => {
                    session.migration_notice = Some("이전 보류 · 기존 위치를 사용합니다. 중단된 zsh 작업을 확인하고 연동 해제 후 앱을 재시작하세요. 이전 후 다시 연동할 수 있습니다.".into());
                    return Ok(session);
                }
                Err(reason) => {
                    session.migration_notice = Some(format!(
                        "이전 보류 · 기존 위치를 사용합니다. {reason} 확인 후 앱을 재시작하세요."
                    ));
                    return Ok(session);
                }
            }
            if fingerprint(&old).is_err() || !old.join("config.json").is_file() {
                session.migration_notice=Some("이전 보류 · 기존 폴더의 VIP 표식, 설정 파일과 권한을 확인하고 앱을 재시작하세요.".into());
                return Ok(session);
            }
        }
        let hash = fingerprint(&old)?;
        session.check_config()?;
        session.check_journal()?;
        session.hosts.validate_record(&session.config)?;
        session.interrupted()?;
        let moving = Phase::Moving(hash);
        if let Some(existing) = record {
            if existing != moving {
                return Err(CONFLICT.into());
            }
        } else {
            phase(&root, None, &moving)?;
        }
        if !contents(&new)?.is_empty()
            || !zsh::detached(&old, home)?
            || fingerprint(&old)? != hash
            || read_phase(&root)? != Some(Phase::Moving(hash))
        {
            return Err(CONFLICT.into());
        }
        swap(&old, &new)?;
        if !contents(&old)?.is_empty() || fingerprint(&new)? != hash {
            return Err(CONFLICT.into());
        }
        session.path = new;
        session.hosts = crate::hosts::Hosts::open(&session.path)?;
        session.check_config()?;
        session.check_journal()?;
        phase(&root, Some(&moving), &Phase::Complete)?;
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::{set, Fake};
    use std::os::unix::fs::{symlink, PermissionsExt};
    fn dirs(home: &Path) -> (PathBuf, PathBuf) {
        fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
        let base = home.join("Library/Application Support");
        (base.join(OLD).join("session"), base.join(NEW))
    }
    #[test]
    fn migration_new_install_no_old_tree_and_both_locks() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let (old, root) = dirs(home);
        let new = root.join("session");
        let session = Session::open_app(&root, home, Fake::default()).unwrap();
        assert_eq!(session.path, new);
        assert!(!old.parent().unwrap().exists());
        assert!(Session::open_app(&root, home, Fake::default()).is_err());
        drop(session);
        let old_session = Session::open(old.clone(), Fake::default()).unwrap();
        assert!(Session::open_app(&root, home, Fake::default()).is_err());
        drop(old_session);
        let before = fs::read(old.join("config.json")).unwrap();
        assert!(Session::open_app(&root, home, Fake::default()).is_err());
        assert_eq!(fs::read(old.join("config.json")).unwrap(), before);
        assert!(new.join("config.json").is_file());
    }
    #[test]
    fn migration_legacy_profile_recovery_and_keychain_survive_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let (old, root) = dirs(home);
        let new = root.join("session");
        let mut s = Session::open(old.clone(), Fake::default()).unwrap();
        s.config=Config::parse(r#"{"version":1,"sets":[
        {"id":"vip","kind":"proxy","name":"old","vip":"192.0.2.2","port":3306,"target":"127.0.0.1:1300","program":"","allPrograms":true},
        {"id":"key","name":"로컬 개발","kind":"environment","variables":[{"key":"test","source":"keychain","secretRef":"a883d19a-713a-4bb3-93e3-b1d16edf3758"}]},
        {"id":"env","name":"local","kind":"environment","variables":[{"key":"KEY","source":"plain","value":"dev"}]}
    ],"profiles":[{"id":"p","name":"old","setIds":["env","vip"]}]}"#).unwrap();
        s.config.store(&old.join("config.json")).unwrap();
        s.switch("env", true).unwrap();
        let env = s.env.clone();
        let address = s.snapshot(home).unwrap().rows[1]["data"]["variables"][0].clone();
        drop(s);
        let mut session = Session::open_app(&root, home, env).unwrap();
        assert_eq!(session.path, new);
        assert!(Session::open(old.clone(), Fake::default()).is_err());
        assert!(!old.join("config.json").exists());
        let snapshot = serde_json::to_value(session.snapshot(home).unwrap()).unwrap();
        assert_eq!(
            snapshot["dataFolder"],
            "~/Library/Application Support/io.github.orsay9.devswitch/"
        );
        assert_eq!(snapshot["rows"][1]["data"]["variables"][0], address);
        assert_eq!(address["service"], "app.devswitch.demo.secret.v1");
        session.switch("env", false).unwrap();
        session
            .edit("".into(), Some(set("other", &[("A", "x")])))
            .unwrap();
        drop(session);
        let mut s = Session::open_app(&root, home, Fake::default()).unwrap();
        assert!(s.switch_profile("p", true).is_err());
        assert!(s.journal.is_empty());
        let mut profile = s.config.profiles[0].clone();
        profile.set_ids.pop();
        s.edit_profile("p", Some(profile)).unwrap();
        s.switch_profile("p", true).unwrap();
        s.switch_profile("p", false).unwrap();
        s.disable_all().unwrap();
        assert!(!s.has_records());
    }
    #[test]
    fn migration_resume_before_and_after_swap_rejects_drift() {
        for stage in 0..4 {
            let tmp = tempfile::tempdir().unwrap();
            let home = tmp.path();
            let (old, root) = dirs(home);
            let new = root.join("session");
            drop(Session::open(old.clone(), Fake::default()).unwrap());
            drop(Session::<Fake>::lock(&new).unwrap());
            phase(&root, None, &Phase::Moving(fingerprint(&old).unwrap())).unwrap();
            if stage % 2 == 1 {
                swap(&old, &new).unwrap();
            }
            if stage > 1 {
                let path = if stage == 2 { &old } else { &new };
                fs::write(path.join("config.json"), "changed").unwrap();
                assert!(Session::open_app(&root, home, Fake::default()).is_err());
                assert_eq!(fs::read(path.join("config.json")).unwrap(), b"changed");
            } else {
                let session = Session::open_app(&root, home, Fake::default()).unwrap();
                assert_eq!(session.path, new);
                assert_eq!(read_phase(&root).unwrap(), Some(Phase::Complete));
            }
        }
    }
    #[test]
    fn migration_suspicious_paths_and_missing_config_do_not_initialize() {
        for stage in 0..4 {
            let tmp = tempfile::tempdir().unwrap();
            let home = tmp.path();
            let (old, root) = dirs(home);
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&old)
                .unwrap();
            match stage {
                0 => fs::write(old.join("recovery.json"), "{}").unwrap(),
                1 => symlink(home.join("external"), old.join("config.json")).unwrap(),
                2 => fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap(),
                _ => symlink(home, &root).unwrap(),
            }
            assert!(Session::open_app(&root, home, Fake::default()).is_err());
            assert!(
                !root.join("session/config.json").exists() && !old.join("config.json").exists()
            );
        }
    }
    #[test]
    fn migration_carries_hosts_vip_and_interruption_independently() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let (old, root) = dirs(home);
        let mut s = Session::open(old.clone(), Fake::default()).unwrap();
        s.edit(
            "".into(),
            Some(Set {
                restore_on_quit: false,
                id: "a".into(),
                name: "A".into(),
                data: Data::Hosts {
                    content: "127.0.0.1 mock.test".into(),
                },
            }),
        )
        .unwrap();
        let before = fs::read(old.join("mock-hosts")).unwrap();
        s.switch("a", true).unwrap();
        drop(s);
        fs::remove_dir(old.join(".devswitch-backup")).unwrap();
        crate::config::write_fixture(
            old.join("switch-pending.json"),
            br#"{"token":"t","on":"a","off":[]}"#,
        )
        .unwrap();
        crate::config::write_fixture(old.join("vip-192.0.2.1.pending"), []).unwrap();
        crate::config::write_fixture(old.join("mock-vip-192.0.2.1"), "present").unwrap();
        let mut s = Session::open_app(&root, home, Fake::default()).unwrap();
        let new = root.join("session");
        assert_eq!(s.path, new);
        s.acknowledge("t").unwrap();
        assert!(s.disable_all().is_err());
        assert_eq!(fs::read(new.join("mock-hosts")).unwrap(), before);
        assert!(new.join("vip-192.0.2.1.pending").exists());
        assert!(new.join("mock-vip-192.0.2.1").exists());
        fs::remove_file(new.join("mock-vip-192.0.2.1")).unwrap();
        s.disable_all().unwrap();
        assert_eq!(s.snapshot(home).unwrap().counts(), (0, 0));
    }

    #[test]
    fn migration_preserves_legacy_v1_until_the_user_removes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let (old, root) = dirs(home);
        let rc = home.join(".zshrc");
        let user = b"# user setting";
        crate::config::write_fixture(&rc, user).unwrap();
        let session = Session::open(old.clone(), Fake::default()).unwrap();
        session.configure_zsh(home, true).unwrap();
        drop(session);
        let original = [include_bytes!("startup-v1.zsh").as_slice(), user].concat();
        fs::write(&rc, &original).unwrap();
        let session = Session::open_app(&root, home, Fake::default()).unwrap();
        assert_eq!(session.path, old);
        assert!(session.configure_zsh(home, true).is_err());
        assert_eq!(fs::read(&rc).unwrap(), original);
        session.configure_zsh(home, false).unwrap();
        drop(session);
        let next = Session::open_app(&root, home, Fake::default()).unwrap();
        assert_eq!(next.path, root.join("session"));
        assert!(!old.join("zsh-bridge").exists());
        assert_eq!(fs::read(rc).unwrap(), user);
    }

    #[test]
    fn migration_waits_for_confirmed_zsh_removal_and_opt_in() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let (old, root) = dirs(home);
        let rc = home.join(".zshrc");
        fs::write(&rc, "# user\n").unwrap();
        fs::set_permissions(&rc, fs::Permissions::from_mode(0o600)).unwrap();
        let session = Session::open(old.clone(), Fake::default()).unwrap();
        session.configure_zsh(home, true).unwrap();
        drop(session);
        let before = fs::read(&rc).unwrap();
        assert!(String::from_utf8_lossy(&before).contains(OLD));
        let session = Session::open_app(&root, home, Fake::default()).unwrap();
        assert_eq!(session.path, old);
        assert!(session.migration_notice.is_some());
        assert_eq!(fs::read(&rc).unwrap(), before);
        session.configure_zsh(home, false).unwrap();
        drop(session);
        let session = Session::open_app(&root, home, Fake::default()).unwrap();
        assert_eq!(session.path, root.join("session"));
        assert_eq!(fs::read(&rc).unwrap(), b"# user\n");
        session.configure_zsh(home, true).unwrap();
        assert!(fs::read_to_string(&rc).unwrap().contains(NEW));
        session.configure_zsh(home, false).unwrap();
        assert_eq!(fs::read(&rc).unwrap(), b"# user\n");
    }

    fn upgrade_with_active_set(home: &Path, mode: u32) -> Session<Fake> {
        let (source, destination) = dirs(home);
        let mut original = Session::open(source.clone(), Fake::default()).unwrap();
        original
            .edit(String::new(), Some(set("active", &[("REGION", "local")])))
            .unwrap();
        original.switch("active", true).unwrap();
        let env = original.env.clone();
        drop(original);
        let lock = source.join("lock");
        fs::set_permissions(&lock, fs::Permissions::from_mode(mode)).unwrap();
        let inode = fs::metadata(lock).unwrap().ino();
        let session = Session::open_app(&destination, home, env).unwrap();
        assert_eq!(session.path, destination.join("session"));
        let migrated = fs::metadata(session.path.join("lock")).unwrap();
        assert_eq!(inode, migrated.ino());
        assert_eq!(
            migrated.mode() & 0o777,
            if mode == 0o664 { 0o600 } else { mode }
        );
        session
    }

    #[test]
    fn regression_finder_metadata_is_not_a_second_session() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let migrated = upgrade_with_active_set(home, 0o600);
        let (old, root) = dirs(home);
        let env = migrated.env.clone();
        drop(migrated);
        let metadata = old.join(".DS_Store");
        fs::write(&metadata, b"finder").unwrap();
        let mut reopened = Session::open_app(&root, home, env).unwrap();
        reopened.disable_all().unwrap();
        assert_eq!(reopened.env.read("REGION").unwrap(), None);
        drop(reopened);
        assert_eq!(fs::read(&metadata).unwrap(), b"finder");
        let extra = old.join("config.json");
        fs::write(&extra, b"conflict").unwrap();
        assert!(Session::open_app(&root, home, Fake::default()).is_err());
        fs::remove_file(&extra).unwrap();
        let outside = home.join("outside");
        fs::rename(&metadata, &outside).unwrap();
        symlink(&outside, &metadata).unwrap();
        assert!(Session::open_app(&root, home, Fake::default()).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"finder");
    }

    #[test]
    fn regression_migration_preserves_readable_lock() {
        let home = tempfile::tempdir().unwrap();
        let mut session = upgrade_with_active_set(home.path(), 0o644);
        session.disable_all().unwrap();
        assert!(session.journal.is_empty());
        assert_eq!(session.env.read("REGION").unwrap(), None);
    }

    #[test]
    fn regression_migration_restricts_group_writable_lock() {
        let home = tempfile::tempdir().unwrap();
        let mut session = upgrade_with_active_set(home.path(), 0o664);
        session.switch("active", false).unwrap();
        assert!(session.journal.is_empty());
        assert_eq!(session.env.read("REGION").unwrap(), None);
    }

    #[test]
    fn lock_repair_rejects_links_nonempty_unsafe_and_busy_files() {
        for case in 0..6 {
            let tmp = tempfile::tempdir().unwrap();
            let home = tmp.path();
            let (old, root) = dirs(home);
            let dir = if case == 5 { root.join("session") } else { old };
            let hold = Session::open(dir.clone(), Fake::default()).unwrap();
            let lock = dir.join("lock");
            let other = home.join("other");
            if case != 4 {
                drop(hold);
            }
            match case {
                0 => fs::hard_link(&lock, &other).unwrap(),
                1 => {
                    fs::rename(&lock, &other).unwrap();
                    symlink(&other, &lock).unwrap();
                }
                2 => fs::write(&lock, b"data").unwrap(),
                _ => {}
            }
            let mode = if case == 3 { 0o666 } else { 0o664 };
            fs::set_permissions(&lock, fs::Permissions::from_mode(mode)).unwrap();
            assert!(Session::open_app(&root, home, Fake::default()).is_err());
            assert_eq!(fs::metadata(&lock).unwrap().mode() & 0o777, mode);
        }
    }

    #[test]
    fn regression_unlinked_shell_reports_invalid_startup_file() {
        let home = tempfile::tempdir().unwrap();
        let (old, root) = dirs(home.path());
        let rc = home.path().join(".zshrc");
        let target = home.path().join("startup");
        fs::write(&target, b"# local").unwrap();
        symlink(&target, &rc).unwrap();
        drop(Session::open(old.clone(), Fake::default()).unwrap());
        let session = Session::open_app(&root, home.path(), Fake::default()).unwrap();
        assert_eq!(session.path, old);
        let cause = session.configure_zsh(home.path(), true).unwrap_err();
        assert_eq!(session.migration_notice.as_ref(), Some(&cause));
        assert!(cause.contains(".zshrc") && !cause.contains("연동 해제"));
        assert_eq!(fs::read_link(rc).unwrap(), target);
        assert_eq!(fs::read(target).unwrap(), b"# local");
    }
}
