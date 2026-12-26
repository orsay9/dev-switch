use super::*;
use crate::config::Profile;

fn profile(id: &str, ids: &[&str]) -> Profile {
    Profile {
        id: id.into(),
        name: id.into(),
        set_ids: ids.iter().map(|s| s.to_string()).collect(),
        color: None,
    }
}

#[test]
fn profiles_preserve_v1_shared_references_order_and_live_records() {
    let (dir, mut s) = fixture();
    let fixture = Config::parse(include_str!("../../../tests/fixture-v1.json")).unwrap();
    assert!(fixture.profiles.is_empty());
    for set in fixture.sets {
        if !set.locked() {
            s.edit(String::new(), Some(set)).unwrap();
        }
    }
    s.edit(String::new(), Some(secret_set("key", ""))).unwrap();
    s.secret("key", "API_TOKEN", secrets::Operation::Add)
        .unwrap();
    s.switch("dev", true).unwrap();
    let original = s.config.sets.clone();
    let journal = s.journal.clone();
    let mut first = profile("first", &["dev", "hosts-local"]);
    first.color = Some("#fF00aA".into());
    s.edit_profile("", Some(first)).unwrap();
    s.edit_profile("", Some(profile("second", &["dev", "hosts-qa"])))
        .unwrap();
    s.move_profile("first", "second").unwrap();
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    assert!(s.config.sets == original && s.journal == journal);
    assert_eq!(s.config.profiles[1].color.as_deref(), Some("#FF00AA"));
    s.switch("dev", false).unwrap();
    let mut renamed = original[0].clone();
    renamed.name = "new".into();
    s.edit("dev".into(), Some(renamed)).unwrap();
    assert!(s.config.profiles.iter().all(|p| p.set_ids[0] == "dev"));
    assert!(s.edit("dev".into(), None).is_err());
    s.edit_profile("first", None).unwrap();
    assert_eq!(s.config.sets.len(), original.len());
    assert_eq!(s.config.profiles.len(), 1);
}

#[test]
fn invalid_members_colors_and_external_changes_cannot_overwrite_config() {
    let (dir, mut s) = fixture();
    s.edit(String::new(), Some(set("other", &[("A", "x")])))
        .unwrap();
    s.edit(String::new(), Some(secret_set("vault", "")))
        .unwrap();
    let path = dir.path().join("config.json");
    let before = fs::read(&path).unwrap();
    for ids in [
        vec![],
        vec!["dev", "dev"],
        vec!["missing"],
        vec!["vault"],
        vec!["dev", "other"],
    ] {
        assert!(s.edit_profile("", Some(profile("test", &ids))).is_err());
    }
    for color in ["#123", "#00000G", "#12345678", "FFFFFF"] {
        let mut p = profile("test", &["dev"]);
        p.color = Some(color.into());
        assert!(s.edit_profile("", Some(p)).is_err());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let broken =
        br#"{"version":1,"sets":[],"profiles":[{"id":"a","name":"test","setIds":["missing"]}]}"#;
    fs::write(&path, broken).unwrap();
    assert!(s.edit_profile("", Some(profile("new", &["dev"]))).is_err());
    assert!(s.config.profiles.is_empty());
    drop(s);
    assert!(Session::open(dir.path().into(), Fake::default()).is_err());
    assert_eq!(fs::read(path).unwrap(), broken);
}

#[test]
fn shared_and_independent_sets_survive_profile_changes_and_manual_reactivation() {
    let (_dir, mut s) = fixture();
    for (id, key) in [
        ("shared", "C"),
        ("manual", "D"),
        ("independent", "E"),
        ("next", "F"),
    ] {
        s.edit("".into(), Some(set(id, &[(key, id)]))).unwrap();
    }
    s.switch("manual", true).unwrap();
    s.switch("independent", true).unwrap();
    s.edit_profile("", Some(profile("local", &["dev", "shared", "manual"])))
        .unwrap();
    s.edit_profile("", Some(profile("remote", &["shared", "next"])))
        .unwrap();
    assert!(s.switch_profile("local", true).unwrap().is_none());
    let shared = s.journal["shared"].clone();
    let before = s.journal.clone();
    let p = s.switch_profile("remote", true).unwrap().unwrap();
    assert_eq!(p.off, ["dev"]);
    assert_eq!(p.members, ["next"]);
    s.cancel_choice(&p.token);
    assert!(s.replace(p.token).is_err());
    assert!(s.journal == before);
    let p = s.switch_profile("remote", true).unwrap().unwrap();
    s.replace(p.token.clone()).unwrap();
    assert!(s.replace(p.token).is_err());
    assert!(s.journal["shared"] == shared);
    assert!(!s.journal.contains_key("dev"));
    s.switch("next", false).unwrap();
    s.switch("next", true).unwrap();
    assert!(s.switch_profile("local", true).unwrap().is_none());
    assert_eq!(s.journal.len(), 5);
    assert!(!s.owned.contains("next") && !s.owned.contains("manual"));
    s.disable_all().unwrap();
    assert!(s.owned.is_empty() && s.selected_profile.is_none());
}

#[test]
fn profile_confirmation_rechecks_external_edits_before_releasing_manual_conflicts() {
    let (_dir, mut s) = fixture();
    s.edit("".into(), Some(set("qa", &[("A", "qa")]))).unwrap();
    s.edit("".into(), Some(set("extra", &[("X", "extra")])))
        .unwrap();
    s.edit_profile("", Some(profile("remote", &["extra", "qa"])))
        .unwrap();
    s.switch("dev", true).unwrap();
    let p = s.switch_profile("remote", true).unwrap().unwrap();
    assert_eq!(p.off, ["dev"]);
    s.env.write("B", Some("external")).unwrap();
    assert!(s.replace(p.token).is_err());
    assert!(s.switch_profile("remote", true).is_err());
    assert_eq!(s.env.read("B").unwrap().as_deref(), Some("external"));
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
    assert!(s.env.read("X").unwrap().is_none());
    assert!(s.interrupted().unwrap().is_none());
}

#[test]
fn profile_failure_rolls_back_only_this_request_and_marks_unresolved_members_on_restart() {
    for external in [false, true] {
        let (dir, mut s) = fixture();
        s.edit("".into(), Some(set("qa", &[("A", "qa")]))).unwrap();
        s.edit("".into(), Some(set("last", &[("Z", "last")])))
            .unwrap();
        s.edit_profile("", Some(profile("local", &["dev"])))
            .unwrap();
        s.edit_profile("", Some(profile("remote", &["qa", "last"])))
            .unwrap();
        s.switch_profile("local", true).unwrap();
        let p = s.switch_profile("remote", true).unwrap().unwrap();
        s.env.fail = Some("Z".into());
        s.env.external_on_failure = external.then(|| "B".into());
        assert!(s.replace(p.token).is_err());
        assert_eq!(s.selected_profile.as_deref(), Some("local"));
        assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
        assert!(s.env.read("Z").unwrap().is_none());
        assert_eq!(s.journal.len(), 1);
        let env = s.env.clone();
        drop(s);
        let mut s = Session::open(dir.path().into(), env).unwrap();
        assert!(s.selected_profile.is_none() && s.owned.is_empty());
        assert_eq!(s.interrupted().unwrap().is_some(), external);
        if external {
            assert!(s.switch_profile("local", true).is_err());
            assert!(s
                .rows()
                .unwrap()
                .iter()
                .all(|r| r["attention"] == true && r["interrupted"].is_string()));
            assert_eq!(s.env.read("B").unwrap().as_deref(), Some("outside"));
        } else {
            assert_eq!(s.snapshot(dir.path()).unwrap().counts(), (1, 0));
        }
    }
}

#[test]
fn hosts_cancel_restores_prior_profile_and_off_only_transition_preserves_shared_set() {
    let (dir, mut s) = fixture();
    for (id, ip) in [("first", "127.0.0.1"), ("second", "192.0.2.2")] {
        s.edit(
            "".into(),
            Some(Set {
                id: id.into(),
                name: id.into(),
                data: Data::Hosts {
                    content: format!("{ip} app.test"),
                },
            }),
        )
        .unwrap();
    }
    s.edit_profile("", Some(profile("local", &["first", "dev"])))
        .unwrap();
    s.edit_profile("", Some(profile("remote", &["second"])))
        .unwrap();
    s.edit_profile("", Some(profile("limited", &["first"])))
        .unwrap();
    s.switch_profile("local", true).unwrap();
    let before = fs::read(dir.path().join("mock-hosts")).unwrap();
    s.hosts.auth = Default::default();
    s.hosts.cancel = true;
    let p = s.switch_profile("remote", true).unwrap().unwrap();
    assert!(s.replace(p.token).unwrap_err().contains("취소"));
    assert_eq!(fs::read(dir.path().join("mock-hosts")).unwrap(), before);
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
    assert!(s.interrupted().unwrap().is_none());
    let p = s.switch_profile("limited", true).unwrap().unwrap();
    assert!(p.members.is_empty());
    s.replace(p.token).unwrap();
    assert!(s.journal.is_empty());
    assert_eq!(fs::read(dir.path().join("mock-hosts")).unwrap(), before);
}

#[test]
fn proxy_profile_conflict_preserves_listener_on_bind_failure_and_rejects_missing_marker() {
    use std::net::TcpListener;
    let (dir, mut s) = fixture();
    let available = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = TcpListener::bind("127.0.0.1:0").unwrap();
    for (id, socket) in [("one", &available), ("two", &busy)] {
        s.edit(
            "".into(),
            Some(Set {
                id: id.into(),
                name: id.into(),
                data: Data::Proxy {
                    all_programs: true,
                    program: String::new(),
                    vip: "192.0.2.9".into(),
                    port: socket.local_addr().unwrap().port(),
                    target: "127.0.0.1:1300".parse().unwrap(),
                },
            }),
        )
        .unwrap();
    }
    drop(available);
    assert!(s
        .edit_profile("", Some(profile("conflict", &["one", "two"])))
        .is_err());
    s.edit_profile("", Some(profile("local", &["one"])))
        .unwrap();
    s.edit_profile("", Some(profile("remote", &["dev", "two"])))
        .unwrap();
    s.switch_profile("local", true).unwrap();
    let p = s.switch_profile("remote", true).unwrap().unwrap();
    assert!(s.replace(p.token).is_err());
    assert!(s.proxies.healthy("one") && s.journal.is_empty() && s.interrupted().unwrap().is_none());
    let p = s.switch_profile("remote", true).unwrap().unwrap();
    let marker = dir.path().join("vip-192.0.2.9.pending");
    fs::remove_file(&marker).unwrap();
    assert!(s.replace(p.token).is_err());
    assert!(s.proxies.healthy("one") && s.journal.is_empty());
    fs::write(marker, "").unwrap();
    s.stop_proxies().unwrap();
}

#[test]
fn turning_off_a_profile_preserves_manual_sets_and_rejects_stale_requests() {
    let (_dir, mut s) = fixture();
    for (id, key) in [("shared", "X"), ("manual", "Y"), ("other", "Z")] {
        s.edit(String::new(), Some(set(id, &[(key, id)]))).unwrap();
    }
    s.edit_profile("", Some(profile("local", &["dev", "shared", "manual"])))
        .unwrap();
    s.edit_profile("", Some(profile("remote", &["shared", "manual"])))
        .unwrap();
    for id in ["manual", "other"] {
        s.switch(id, true).unwrap();
    }
    let before = s.journal.clone();
    s.switch_profile("local", true).unwrap();
    let p = s.switch_profile("remote", true).unwrap().unwrap();
    s.replace(p.token).unwrap();
    assert!(s.switch_profile("local", false).is_err());
    assert!(s.journal.contains_key("shared"));
    assert!(s.switch_profile("remote", false).unwrap().is_none());
    assert!(s.selected_profile.is_none() && s.owned.is_empty());
    assert!(s.journal == before);
    assert!(s.switch_profile("remote", false).is_err());

    s.switch_profile("local", true).unwrap();
    s.switch("dev", false).unwrap();
    s.switch("dev", true).unwrap();
    s.switch_profile("local", false).unwrap();
    assert!(s.journal.contains_key("dev") && !s.journal.contains_key("shared"));
    assert_eq!(s.journal.len(), 3);
}

#[test]
fn profile_off_rechecks_ownership_and_rolls_back_on_cancel() {
    let (dir, mut s) = fixture();
    s.edit(
        String::new(),
        Some(Set {
            id: "api".into(),
            name: "API".into(),
            data: Data::Hosts {
                content: "127.0.0.1 api.test".into(),
            },
        }),
    )
    .unwrap();
    s.edit_profile("", Some(profile("local", &["dev", "api"])))
        .unwrap();
    s.switch_profile("local", true).unwrap();
    let hosts = dir.path().join("mock-hosts");
    let before = fs::read(&hosts).unwrap();
    let journal = s.journal.clone();

    s.env.write("A", Some("external")).unwrap();
    assert!(s.switch_profile("local", false).is_err());
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some("external"));
    assert_eq!(fs::read(&hosts).unwrap(), before);
    assert!(s.interrupted().unwrap().is_none());
    s.env.write("A", Some("dev")).unwrap();
    s.hosts.auth = Default::default();
    s.hosts.cancel = true;
    assert!(s.switch_profile("local", false).is_err());
    assert!(s.journal == journal && s.interrupted().unwrap().is_none());
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
    assert_eq!(fs::read(&hosts).unwrap(), before);
    assert_eq!(s.selected_profile.as_deref(), Some("local"));
    assert_eq!(s.owned.len(), 2);
    s.hosts.cancel = false;
    s.switch_profile("local", false).unwrap();
    assert!(s.journal.is_empty() && s.hosts.ids().unwrap().is_empty());
    assert!(s.selected_profile.is_none() && s.owned.is_empty());
}
