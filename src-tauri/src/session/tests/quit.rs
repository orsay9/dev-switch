use super::*;

fn hosts(id: &str) -> Set {
    serde_json::from_value(serde_json::json!({
        "id":id,"name":id,"kind":"hosts",
        "content":format!("127.0.0.1 {id}.test {id}.alias.test # ignored.test")
    }))
    .unwrap()
}

fn select(s: &mut Session<Fake>, id: &str) {
    let mut draft = s.find(id).unwrap().clone();
    draft.restore_on_quit = true;
    s.edit(id.into(), Some(draft)).unwrap();
}

#[test]
fn old_settings_keep_everything_and_aliases_exclude_comments() {
    let (dir, mut s) = fixture();
    s.edit("".into(), Some(hosts("local"))).unwrap();
    s.switch("dev", true).unwrap();
    s.switch("local", true).unwrap();
    let before = fs::read(dir.path().join("mock-hosts")).unwrap();
    let journal = s.journal.clone();
    s.restore_on_quit().unwrap();
    assert!(s.journal == journal);
    assert_eq!(fs::read(dir.path().join("mock-hosts")).unwrap(), before);
    assert!(!fs::read_to_string(dir.path().join("config.json"))
        .unwrap()
        .contains("restoreOnQuit"));
    let rows = s.rows().unwrap();
    assert_eq!(rows[0]["restoreOnQuit"], false);
    assert_eq!(
        rows[1]["aliases"],
        serde_json::json!(["local.alias.test", "local.test"])
    );
}

#[test]
fn restart_restores_selected_only_even_after_auth_cancel() {
    let (dir, mut s) = fixture();
    s.env.values.borrow_mut().insert("A".into(), "".into());
    s.edit("".into(), Some(set("keep", &[("C", "other")])))
        .unwrap();
    for id in ["one", "two", "three"] {
        s.edit("".into(), Some(hosts(id))).unwrap();
    }
    for id in ["dev", "keep", "one", "two", "three"] {
        s.switch(id, true).unwrap();
    }
    for id in ["dev", "one", "two"] {
        select(&mut s, id);
    }
    let env = s.env.clone();
    let path = dir.path().join("mock-hosts");
    let before = fs::read(&path).unwrap();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    assert_eq!(s.rows().unwrap()[0]["restoreOnQuit"], true);
    s.hosts.cancel = true;
    assert!(s.restore_on_quit().is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some(""));
    assert_eq!(s.env.read("B").unwrap(), None);
    assert_eq!(s.env.read("C").unwrap().as_deref(), Some("other"));
    assert!(s.journal.contains_key("keep") && !s.journal.contains_key("dev"));
    assert_eq!(s.snapshot(dir.path()).unwrap().counts(), (2, 2));
    s.hosts.cancel = false;
    s.hosts.requests.set(0);
    s.restore_on_quit().unwrap();
    assert_eq!(s.hosts.requests.get(), 2); // 권한 조회 한 번, 실제 교체 한 번
    assert_eq!(s.hosts.ids().unwrap(), ["three".to_owned()].into());
    let content = fs::read_to_string(path).unwrap();
    assert!(
        content.contains("localhost")
            && content.contains("three.test")
            && !content.contains("one.test")
            && !content.contains("two.test")
    );
    s.hosts.auth = Default::default();
    s.hosts.cancel = true;
    s.restore_on_quit().unwrap();
    assert_eq!(s.hosts.requests.get(), 2); // 다시 종료해도 추가 요청 없음
}

#[test]
fn external_changes_block_quit_and_preserve_unresolved_keys_on_restart() {
    let (dir, mut s) = fixture();
    select(&mut s, "dev");
    s.switch("dev", true).unwrap();
    s.env
        .values
        .borrow_mut()
        .insert("B".into(), "outside".into());
    assert!(s.restore_on_quit().is_err());
    assert_eq!(s.env.read("A").unwrap(), None);
    assert_eq!(s.journal["dev"].len(), 1);
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    assert!(s.restore_on_quit().is_err());
    assert_eq!(s.env.read("B").unwrap().as_deref(), Some("outside"));
    s.forget("dev").unwrap();
    s.restore_on_quit().unwrap();
    assert_eq!(s.env.read("B").unwrap().as_deref(), Some("outside"));
}

#[test]
fn reject_automatic_restoration_for_keychain_and_proxy() {
    for set in [
        serde_json::to_value(secret_set("vault", "demo-secret-01")).unwrap(),
        serde_json::json!({"id":"p","name":"p","kind":"proxy","program":"client.a","vip":"db.example.test","port":3306,"target":"192.0.2.10:13306"}),
    ] {
        let mut config = serde_json::json!({"version":1,"sets":[set]});
        assert!(Config::parse(&config.to_string()).is_ok());
        config["sets"][0]["restoreOnQuit"] = true.into();
        assert!(Config::parse(&config.to_string()).is_err());
    }
}

#[test]
fn unverified_last_hosts_removal_blocks_until_backup_is_resolved() {
    let (dir, mut s) = fixture();
    s.edit("".into(), Some(hosts("one"))).unwrap();
    select(&mut s, "one");
    s.switch("one", true).unwrap();
    fs::write(dir.path().join("mock-keep-backup"), "").unwrap();
    assert!(s.restore_on_quit().is_err());
    assert!(s.hosts.ids().unwrap().is_empty());
    assert!(s.hosts.needs_recovery().unwrap());
    drop(s);
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    assert!(s.restore_on_quit().is_err());
    fs::remove_file(dir.path().join(".devswitch-backup/previous")).unwrap();
    s.restore_on_quit().unwrap();
    assert!(!s.hosts.needs_recovery().unwrap());
    assert_eq!(
        fs::read(dir.path().join("mock-hosts")).unwrap(),
        b"127.0.0.1 localhost"
    );
}

#[test]
fn external_edits_and_interrupted_switch_prevent_automatic_writes() {
    let (dir, mut s) = fixture();
    select(&mut s, "dev");
    s.switch("dev", true).unwrap();
    let writes = s.env.writes.get();
    for (name, bytes) in [
        (
            "switch-pending.json",
            r#"{"on":"dev","off":[],"token":"run"}"#,
        ),
        ("recovery.json", "{}"),
        ("config.json", r#"{"version":1,"sets":[]}"#),
    ] {
        let path = dir.path().join(name);
        let saved = fs::read(&path).ok();
        crate::config::write_fixture(&path, bytes).unwrap();
        assert!(s.restore_on_quit().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        assert_eq!(s.env.writes.get(), writes);
        if let Some(saved) = saved {
            fs::write(path, saved).unwrap();
        } else {
            fs::remove_file(path).unwrap();
        }
    }
    s.restore_on_quit().unwrap();
    assert!(s.journal.is_empty());
}

#[test]
fn disabling_preference_restores_v1_shape_without_turning_set_off() {
    let (dir, mut s) = fixture();
    let config = dir.path().join("config.json");
    let original = fs::read(&config).unwrap();
    s.switch("dev", true).unwrap();
    select(&mut s, "dev");
    let mut draft = s.find("dev").unwrap().clone();
    draft.restore_on_quit = false;
    s.edit("dev".into(), Some(draft)).unwrap();
    s.restore_on_quit().unwrap();
    assert_eq!(fs::read(config).unwrap(), original);
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
    assert!(s.journal.contains_key("dev"));
}

#[test]
fn vip_confirmation_precedes_all_changes_and_never_bypasses_restore_errors() {
    let (dir, mut s) = fixture();
    select(&mut s, "dev");
    s.switch("dev", true).unwrap();
    let marker = dir.path().join("vip-192.0.2.12.pending");
    crate::config::write_fixture(&marker, "").unwrap();
    fs::write(dir.path().join("mock-vip-192.0.2.12"), "unknown").unwrap();
    let writes = s.env.writes.get();
    assert!(matches!(s.prepare_quit(false), Err(QuitFailure::Vip(_))));
    assert_eq!(s.env.writes.get(), writes);
    s.env.fail = Some("A".into());
    assert!(matches!(s.prepare_quit(true), Err(QuitFailure::Restore(_))));
    assert!(s.journal["dev"].contains_key("A"));
    s.env.fail = None;
    s.prepare_quit(true).unwrap();
    assert!(s.journal.is_empty());
    assert!(marker.exists());
}
