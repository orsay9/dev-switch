use super::*;

fn add(s: &mut Session<Fake>, draft: Set) {
    s.edit(String::new(), Some(draft)).unwrap();
}

#[test]
fn plan_is_read_only_and_replaces_only_confirmed_owners() {
    let (dir, mut s) = fixture();
    add(&mut s, set("db", &[("DB", "db-value")]));
    add(&mut s, set("other", &[("OTHER", "unrelated")]));
    add(
        &mut s,
        set(
            "qa",
            &[("A", "qa-value"), ("DB", "qa-db"), ("NEW", "new-value")],
        ),
    );
    s.env.values.borrow_mut().insert("DB".into(), String::new());
    for id in ["dev", "db", "other"] {
        assert!(s.activate(id).unwrap().is_none());
    }
    let path = dir.path().join("recovery.json");
    let journal = fs::read(&path).unwrap();
    let values = s.env.values.borrow().clone();
    let proposal = s.activate("qa").unwrap().unwrap();
    let data = serde_json::to_value(&proposal).unwrap();
    assert_eq!(data["off"], serde_json::json!(["db", "dev"]));
    assert_eq!(data["on"], "qa");
    assert!(!data.to_string().contains("value"));
    assert_eq!(fs::read(path).unwrap(), journal);
    assert_eq!(*s.env.values.borrow(), values);
    assert!(!dir.path().join("switch-pending.json").exists());
    s.replace(proposal.token.clone()).unwrap();
    assert!(s.replace(proposal.token).is_err());
    assert_eq!(s.env.read("A").unwrap().unwrap(), "qa-value");
    assert_eq!(s.env.read("B").unwrap(), None);
    assert_eq!(s.env.read("OTHER").unwrap().unwrap(), "unrelated");
    assert_eq!(s.journal.len(), 2);
    s.switch("qa", false).unwrap();
    assert_eq!(s.env.read("DB").unwrap(), Some(String::new()));
    assert_eq!(s.env.read("A").unwrap(), None);
}

#[test]
fn stale_confirmation_external_edit_and_keychain_are_blocked() {
    let (_dir, mut s) = fixture();
    add(&mut s, set("qa", &[("A", "qa"), ("NEW", "new")]));
    add(
        &mut s,
        Set {
            id: "key".into(),
            name: "key".into(),
            data: Data::Environment {
                variables: vec![Variable::Keychain {
                    key: "A".into(),
                    secret_ref: String::new(),
                }],
            },
        },
    );
    s.secret("key", "A", secrets::Operation::Add).unwrap();
    let registered = s.vault.items.clone();
    assert!(s.activate("key").is_err());
    s.switch("dev", true).unwrap();
    let cancelled = s.activate("qa").unwrap().unwrap().token;
    s.cancel_choice(&cancelled);
    assert!(s.replace(cancelled).is_err());
    let token = s.activate("qa").unwrap().unwrap().token;
    s.switch("dev", false).unwrap();
    s.switch("dev", true).unwrap();
    assert!(s.replace(token).is_err());
    let token = s.activate("qa").unwrap().unwrap().token;
    s.env.write("NEW", Some("manual")).unwrap();
    assert!(s.replace(token).is_err());
    assert!(s.activate("qa").is_err());
    s.env.write("NEW", None).unwrap();
    let token = s.activate("qa").unwrap().unwrap().token;
    s.env.write("B", Some("outside")).unwrap();
    assert!(s.replace(token).is_err());
    assert!(s.activate("qa").is_err());
    assert_eq!(s.env.read("A").unwrap().unwrap(), "dev");
    assert_eq!(s.env.read("B").unwrap().unwrap(), "outside");
    s.env.write("B", Some("")).unwrap();
    let token = s.activate("qa").unwrap().unwrap().token;
    s.replace(token).unwrap();
    assert_eq!(s.vault.items, registered);
}

#[test]
fn partial_disable_or_failed_apply_restores_only_released_keys() {
    for fail in ["A", "Z"] {
        let (dir, mut s) = fixture();
        add(&mut s, set("qa", &[("A", "qa"), ("Z", "last")]));
        s.switch("dev", true).unwrap();
        let journal = s.journal.clone();
        let before = s.env.values.borrow().clone();
        let token = s.activate("qa").unwrap().unwrap().token;
        s.env.fail = Some(fail.into());
        assert!(s.replace(token).is_err());
        assert!(s.journal == journal);
        assert_eq!(*s.env.values.borrow(), before);
        assert!(!dir.path().join("switch-pending.json").exists());
    }
}

#[test]
fn failed_compensation_keeps_external_edits_and_warning_across_restart() {
    let (dir, mut s) = fixture();
    add(&mut s, set("qa", &[("A", "qa"), ("Z", "last")]));
    add(&mut s, set("other", &[("X", "keep")]));
    s.switch("dev", true).unwrap();
    s.switch("other", true).unwrap();
    let token = s.activate("qa").unwrap().unwrap().token;
    s.env.fail = Some("Z".into());
    s.env.external_on_failure = Some("B".into());
    assert!(s.replace(token.clone()).is_err());
    assert_eq!(s.env.read("A").unwrap().unwrap(), "dev");
    assert_eq!(s.env.read("B").unwrap().unwrap(), "outside");
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    let rows = s.rows().unwrap();
    assert_eq!(s.snapshot(dir.path()).unwrap().counts(), (1, 2));
    for row in &rows[..2] {
        assert_eq!(row["attention"], true);
        assert_eq!(row["interrupted"], token);
    }
    assert!(s.edit("qa".into(), None).is_err());
    assert!(s.acknowledge("old").is_err());
    s.acknowledge(&token).unwrap();
    assert_eq!(s.env.read("B").unwrap().unwrap(), "outside");
    assert_eq!(s.env.read("X").unwrap().unwrap(), "keep");
    assert_eq!(s.rows().unwrap()[0]["attention"], true);
    assert_eq!(s.rows().unwrap()[1]["attention"], false);
}

#[test]
fn hosts_aliases_cancel_manual_edit_and_atomic_replacement() {
    let (dir, mut s) = fixture();
    for (name, content) in [
        ("local", "127.0.0.1 local.test api.test"),
        ("db", "127.0.0.1 db.test"),
        ("qa", "192.0.2.10 API.test db.test qa.test"),
        ("other", "127.0.0.1 unrelated.test"),
    ] {
        add(
            &mut s,
            Set {
                id: name.into(),
                name: name.into(),
                data: Data::Hosts {
                    content: content.into(),
                },
            },
        );
    }
    for id in ["local", "db", "other"] {
        s.switch(id, true).unwrap();
    }
    let file = dir.path().join("mock-hosts");
    let before = fs::read_to_string(&file).unwrap();
    let p = s.activate("qa").unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&p).unwrap()["off"],
        serde_json::json!(["db", "local"])
    );
    fs::write(&file, format!("{before}::1 qa.test\n")).unwrap();
    assert!(s.replace(p.token).is_err());
    assert!(s.activate("qa").is_err());
    fs::write(&file, &before).unwrap();
    s.hosts.auth = Default::default();
    s.hosts.cancel = true;
    let p = s.activate("qa").unwrap().unwrap();
    assert!(s.replace(p.token).unwrap_err().contains("취소"));
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
    s.hosts.cancel = false;
    let p = s.activate("qa").unwrap().unwrap();
    s.replace(p.token).unwrap();
    let after = fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("unrelated.test")
            && after.contains("qa.test")
            && !after.contains("local.test")
    );
    assert_eq!(s.hosts.ids().unwrap().len(), 2);
    s.disable_all().unwrap();
}

#[test]
fn proxy_port_failure_rebinds_original_and_protects_unknown_vip() {
    use std::net::TcpListener;
    let (dir, mut s) = fixture();
    let available = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = TcpListener::bind("127.0.0.1:0").unwrap();
    for (name, socket) in [("one", &available), ("two", &busy)] {
        add(
            &mut s,
            Set {
                id: name.into(),
                name: name.into(),
                data: Data::Proxy {
                    all_programs: true,
                    program: String::new(),
                    vip: "192.0.2.3".into(),
                    port: socket.local_addr().unwrap().port(),
                    target: "127.0.0.1:1300".parse().unwrap(),
                },
            },
        );
    }
    drop(available);
    let foreign = dir.path().join("mock-vip-192.0.2.3");
    fs::write(&foreign, "present").unwrap();
    assert!(s.activate("two").is_err());
    assert!(!s.has_records());
    fs::remove_file(&foreign).unwrap();
    s.switch("one", true).unwrap();
    let token = s.activate("two").unwrap().unwrap().token;
    assert!(s.replace(token).is_err());
    assert!(s.proxies.healthy("one") && !s.proxies.contains("two"));
    assert!(s.interrupted().unwrap().is_none());
    s.stop_proxies().unwrap();
}

#[test]
fn interruption_after_release_is_reviewed_without_automatic_replay() {
    let (dir, mut s) = fixture();
    add(&mut s, set("qa", &[("A", "qa")]));
    s.switch("dev", true).unwrap();
    let log = dir.path().join("switch-pending.json");
    fs::write(&log, br#"{"token":"review","off":["dev"],"on":"qa"}"#).unwrap();
    s.switch("dev", false).unwrap();
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    assert_eq!(s.snapshot(dir.path()).unwrap().counts(), (0, 2));
    assert!(s.activate("qa").is_err());
    assert!(s.env.values.borrow().is_empty());
    s.acknowledge("review").unwrap();
    assert!(!log.exists());
    assert_eq!(s.snapshot(dir.path()).unwrap().counts(), (0, 0));
    assert!(s.env.values.borrow().is_empty());
}
