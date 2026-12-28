use super::*;
fn config() -> Config {
    Config::parse(r##"{"version":1,"sets":[
        {"kind":"hosts","id":"a","name":"A","content":"# ' $(false) $HOME\r\n127.0.0.1\tA.test alias.TEST.\n"},
        {"kind":"hosts","id":"b","name":"B","content":"::1 b.test"},
        {"kind":"hosts","id":"c","name":"C","content":"::1 ALIAS.test"}
    ]}"##).unwrap()
}
#[test]
fn round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let original = b"# \xff\r\n\r\n127.0.0.1 localhost";
    fs::write(&h.path, original).unwrap();
    let c = config();
    h.change(&c, Some(("a", true))).unwrap();
    assert!(!dir.path().join(".devswitch-backup/previous").exists());
    assert!(h
        .change(&c, Some(("c", true)))
        .unwrap_err()
        .contains("alias.test"));
    h.change(&c, Some(("b", true))).unwrap();
    h.change(&c, Some(("a", false))).unwrap();
    assert_eq!(h.status(&c).unwrap().active, BTreeSet::from(["b".into()]));
    h.change(&c, None).unwrap();
    assert_eq!(h.read().unwrap(), original);
    assert!(!dir.path().join(".devswitch-backup/previous").exists());
}

#[test]
fn marker_prefilter_preserves_case_whitespace_and_damaged_lines() {
    for line in [
        b"# BeGiN\t dEvSwItCh\r\n".as_slice(),
        "# end\u{2003}Devswitch".as_bytes(),
        b"\xff# END DEVSWITCH extra",
        b"# prefixBEGIN DEVSWITCH_suffix",
    ] {
        assert!(marker(line));
    }
    for line in [
        b"127.0.0.1 devswitch.test".as_slice(),
        b"# BEGIN other",
        b"# END DEV SWITCH",
    ] {
        assert!(!marker(line));
    }
}

#[test]
fn reject_unowned_markers_manual_alias_and_tampering() {
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let c = config();
    for input in [
        "# BEGIN DEVSWITCH\n",
        "# END DEVSWITCH\n",
        "# begin  devswitch\n# END DEVSWITCH\n",
        "::1 other ALIAS.TEST. # hi\n",
    ] {
        fs::write(&h.path, input).unwrap();
        assert!(h.change(&c, Some(("a", true))).is_err());
        assert_eq!(h.read().unwrap(), input.as_bytes());
    }
    fs::write(&h.path, "").unwrap();
    h.change(&c, Some(("a", true))).unwrap();
    let saved = fs::read_to_string(&h.path).unwrap();
    for edit in [
        saved.replace("A.test", "external.test"),
        saved.replace(END, ""),
        saved.repeat(2),
    ] {
        fs::write(&h.path, &edit).unwrap();
        assert!(h.status(&c).is_err());
        assert!(h.change(&c, None).is_err());
        assert_eq!(h.read().unwrap(), edit.as_bytes());
    }
    fs::write(&h.path, &saved).unwrap();
    fs::remove_file(&h.record).unwrap();
    assert!(h.change(&c, None).is_err());
    assert_eq!(h.read().unwrap(), saved.as_bytes());
}

#[test]
fn preserve_both_sides_after_restart_and_reject_stale_write() {
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let c = config();
    h.change(&c, Some(("b", true))).unwrap();
    let old = h.read().unwrap();
    let (range, _) = h.load().unwrap().observed(&old).locate(&c, &old).unwrap();
    let edited = [b"# front\r\n".as_slice(), &old, b"::1 added.test\n"].concat();
    fs::write(&h.path, &edited).unwrap();
    assert!(h.write(&old, range, "", &h.permissions().unwrap()).is_err());
    assert_eq!(h.read().unwrap(), edited);
    let reopened = Hosts::open(dir.path()).unwrap();
    reopened.change(&c, None).unwrap();
    assert_eq!(
        h.read().unwrap(),
        b"# front\r\n127.0.0.1 localhost\n::1 added.test\n"
    );
}

#[test]
fn cancelled_or_failed_write_keeps_file_and_record() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut h = Hosts::open(dir.path()).unwrap();
    let c = config();
    let original = h.read().unwrap();
    h.cancel = true;
    assert!(h
        .change(&c, Some(("b", true)))
        .unwrap_err()
        .contains("취소"));
    h.cancel = false;
    fs::set_permissions(&h.path, fs::Permissions::from_mode(0o640)).unwrap();
    fs::write(dir.path().join(".devswitch-backup"), "occupied").unwrap();
    assert!(h.change(&c, Some(("b", true))).is_err());
    assert!(h.ids().unwrap().is_empty());
    assert_eq!(h.read().unwrap(), original);
    assert_eq!(
        fs::metadata(&h.path).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[test]
fn pending_record_recovers_only_after_matching_write() {
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let c = config();
    let before = h.read().unwrap();
    h.change(&c, Some(("b", true))).unwrap();
    let after = h.read().unwrap();
    let confirmed = h.load().unwrap();
    h.save(
        &confirmed,
        &State {
            pending: Some((confirmed.current.clone(), digest(&after))),
            ..State::default()
        },
    )
    .unwrap();
    fs::write(&h.path, &before).unwrap();
    let status = h.status(&c).unwrap();
    assert!(status.active.is_empty());
    assert!(status.protected.contains("b"));
    fs::write(&h.path, &after).unwrap();
    assert!(h.status(&c).unwrap().active.contains("b"));
    fs::write(&h.path, [after, b"# changed".to_vec()].concat()).unwrap();
    assert!(h.status(&c).is_err());
}

#[test]
fn preserve_owner_mode_and_acl() {
    use std::{os::unix::fs::MetadataExt, process::Command};
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    assert!(Command::new("/bin/chmod")
        .args(["+a", "everyone allow read"])
        .arg(&h.path)
        .status()
        .unwrap()
        .success());
    let fingerprint = || {
        let meta = fs::metadata(&h.path).unwrap();
        let out = Command::new("/bin/ls")
            .arg("-ledn")
            .arg(&h.path)
            .output()
            .unwrap();
        assert!(out.status.success());
        let acl = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!acl.is_empty());
        (meta.uid(), meta.gid(), meta.mode(), acl)
    };
    let before = fingerprint();
    let c = config();
    h.change(&c, Some(("a", true))).unwrap();
    assert_eq!(fingerprint(), before);
    h.change(&c, None).unwrap();
    assert_eq!(fingerprint(), before);
}

#[test]
fn unverified_write_is_not_reported_as_success() {
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let c = config();
    h.change(&c, Some(("b", true))).unwrap();
    let state = h.load().unwrap();
    h.save(
        &state,
        &State {
            current: state.current.clone(),
            verify: true,
            ..State::default()
        },
    )
    .unwrap();
    assert!(h.status(&c).is_err());
    h.change(&c, None).unwrap();
    assert!(h.status(&c).unwrap().active.is_empty());
}

#[test]
fn last_off_retry_preserves_a_record_changed_during_verification() {
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let original = State {
        verify: true,
        ..State::default()
    };
    h.save(&State::default(), &original).unwrap();
    h.verify(&h.read().unwrap(), None).unwrap();
    let external = br#"{"current":{"ids":["b"],"separator":true,"hash":"other"},"verify":true}"#;
    fs::write(&h.record, external).unwrap();
    assert!(h
        .save(&original, &State::default())
        .unwrap_err()
        .contains("외부"));
    assert_eq!(fs::read(&h.record).unwrap(), external);
}

#[test]
fn last_off_retries_verify_without_replacing_hosts_or_overwriting_backup() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let c = config();
    let original = h.read().unwrap();
    fs::set_permissions(&h.path, fs::Permissions::from_mode(0o640)).unwrap();
    h.change(&c, Some(("b", true))).unwrap();
    let backup = dir.path().join(".devswitch-backup/previous");
    let previous = h.read().unwrap();
    fs::write(dir.path().join("mock-keep-backup"), "").unwrap();
    assert!(h.change(&c, None).is_err());
    assert_eq!(h.read().unwrap(), original);
    let state = h.load().unwrap();
    assert!(state.current.ids.is_empty() && state.verify);
    assert_eq!(state.permissions, Some(h.permissions().unwrap().1));
    let record = fs::read(&h.record).unwrap();
    let meta = fs::metadata(&h.path).unwrap();
    assert!(h.change(&c, None).is_err());
    assert!(h.status(&c).is_err());
    drop(h);

    let mut h = Hosts::open(dir.path()).unwrap();
    assert!(h.status(&c).is_err());
    h.cancel = true;
    assert!(h.change(&c, None).unwrap_err().contains("취소"));
    h.cancel = false;
    assert!(h.change(&c, Some(("b", false))).is_err());
    assert!(h.change(&c, Some(("b", true))).is_err());
    assert_eq!(fs::read(&backup).unwrap(), previous);
    fs::remove_file(&backup).unwrap();
    // 허용 가능한 모드라도 교체 전과 다르면 자동으로 수락하지 않는다.
    fs::set_permissions(&h.path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(h.change(&c, None).is_err());
    fs::set_permissions(&h.path, meta.permissions()).unwrap();
    let chmod = |args: &[&str]| {
        assert!(std::process::Command::new("/bin/chmod")
            .args(args)
            .arg(&h.path)
            .status()
            .unwrap()
            .success());
    };
    chmod(&["+a", "everyone allow read"]);
    assert!(h.change(&c, None).is_err());
    chmod(&["-N"]);
    assert_eq!(fs::read(&h.record).unwrap(), record);
    assert!(h.status(&c).is_err());

    h.change(&c, None).unwrap();
    assert_eq!(h.read().unwrap(), original);
    assert_eq!(fs::metadata(&h.path).unwrap().ino(), meta.ino());
    drop(h);
    let mut h = Hosts::open(dir.path()).unwrap();
    h.cancel = true;
    assert!(h.status(&c).unwrap().active.is_empty());
    h.change(&c, None).unwrap();
}

#[test]
fn last_off_legacy_record_requires_safe_permissions_and_confirmed_backup_absence() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let c = config();
    let legacy =
        br#"{"current":{"ids":[],"separator":false,"hash":""},"verify":true,"pending":null}"#;
    crate::config::write_fixture(&h.record, legacy).unwrap();
    let vault = dir.path().join(".devswitch-backup");
    let backup = vault.join("previous");
    fs::create_dir(&vault).unwrap();
    fs::set_permissions(&vault, fs::Permissions::from_mode(0o700)).unwrap();
    symlink("missing", &backup).unwrap();
    assert!(h.change(&c, None).is_err());
    assert!(backup.is_symlink());
    fs::remove_file(&backup).unwrap();
    fs::set_permissions(&vault, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(h.change(&c, None).is_err());
    fs::remove_dir(&vault).unwrap();
    let saved = dir.path().join("unavailable");
    fs::rename(&h.path, &saved).unwrap();
    assert_eq!(h.change(&c, None).unwrap_err(), VERIFY);
    assert_eq!(h.status(&c).err().unwrap(), VERIFY);
    fs::rename(&saved, &h.path).unwrap();
    fs::set_permissions(&h.path, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(h.change(&c, None).is_err());
    assert_eq!(fs::read(&h.record).unwrap(), legacy);
    fs::set_permissions(&h.path, fs::Permissions::from_mode(0o644)).unwrap();
    h.change(&c, None).unwrap();
    assert!(!vault.exists());
    assert!(h.status(&c).unwrap().active.is_empty());
}

#[test]
fn authorization_scope_is_app_not_switch_or_window() {
    let dir = tempfile::tempdir().unwrap();
    let auth = Authorization::default();
    let c = config();
    let mut first = Hosts::open(dir.path()).unwrap();
    first.auth = auth.clone();
    first.cancel = true;
    // 충돌·조회·이미 꺼진 항목은 인증하지 않는다.
    first.status(&c).unwrap();
    first.change(&c, None).unwrap();
    assert!(first.change(&c, Some(("a", true))).is_err());
    first.cancel = false;
    first.change(&c, Some(("a", true))).unwrap();
    first.cancel = true; // 새 인증을 시도하면 실패하도록 고정한다.
    first.change(&c, Some(("b", true))).unwrap();
    first.change(&c, None).unwrap();
    drop(first);
    let mut reopened = Hosts::open(dir.path()).unwrap();
    reopened.auth = auth.clone();
    reopened.cancel = true;
    reopened.change(&c, Some(("a", true))).unwrap();
    drop(reopened);
    drop(auth);
    let mut restarted = Hosts::open(dir.path()).unwrap();
    restarted.cancel = true;
    assert!(restarted.change(&c, None).unwrap_err().contains("취소"));
    assert!(restarted.status(&c).unwrap().active.contains("a"));
    restarted.cancel = false;
    restarted.change(&c, None).unwrap();
}

#[test]
fn lost_reply_keeps_both_states_until_writer_exit_and_matching_file() {
    let dir = tempfile::tempdir().unwrap();
    let h = Hosts::open(dir.path()).unwrap();
    let c = config();
    let before = h.read().unwrap();
    h.change(&c, Some(("b", true))).unwrap();
    let after = h.read().unwrap();
    let applied = h.load().unwrap();
    let mut pending = State {
        pending: Some((applied.current.clone(), digest(&after))),
        verify: true,
        permissions: Some(h.permissions().unwrap().1),
        writer: Some((std::process::id() as i32, digest(&before))),
        ..State::default()
    };
    h.save(&applied, &pending).unwrap();
    drop(h);
    let h = Hosts::open(dir.path()).unwrap();
    fs::write(&h.path, &before).unwrap();
    assert!(h.change(&c, None).is_err());
    assert!(h.load().unwrap() == pending);
    fs::write(&h.path, &after).unwrap();
    assert!(h.change(&c, None).is_err());
    let saved = h.load().unwrap();
    pending.writer.as_mut().unwrap().0 = i32::MAX;
    h.save(&saved, &pending).unwrap();
    fs::write(&h.path, b"# external").unwrap();
    assert!(h.change(&c, None).is_err());
    assert!(h.load().unwrap() == pending);
    fs::write(&h.path, &after).unwrap();
    h.change(&c, None).unwrap();
    assert_eq!(h.read().unwrap(), before);
}

#[test]
fn disconnected_perl_writer_can_still_replace_a_temporary_file() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let delay = dir.path().join("mock-delay");
    fs::write(&delay, []).unwrap();
    let c = config();
    let h = Hosts::open(dir.path()).unwrap();
    let original = h.read().unwrap();
    assert_eq!(
        h.change(&c, Some(("b", true))).unwrap_err(),
        writer::DISCONNECTED
    );
    let pending = h.load().unwrap();
    assert!(pending.verify && pending.writer.is_some() && pending.pending.is_some());
    assert_eq!(h.read().unwrap(), original);
    drop(h);
    let h = Hosts::open(dir.path()).unwrap();
    assert!(h.change(&c, None).unwrap_err().contains("작성기"));
    assert!(h.load().unwrap() == pending);
    fs::remove_file(delay).unwrap();
    let start = Instant::now();
    while h.read().unwrap() == original || h.inspect().is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "임시 파일 교체 및 작성기 종료 대기"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(h.status(&c).is_err());
    h.change(&c, None).unwrap();
    assert_eq!(h.read().unwrap(), original);
    assert!(!h.needs_recovery().unwrap());
}
