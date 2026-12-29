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
                restore_on_quit: false,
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
fn mixed_profiles_fail_before_any_changes_in_both_orders() {
    let (dir, mut s) = legacy_fixture();
    s.edit("".into(), Some(set("keep", &[("OTHER", "user")])))
        .unwrap();
    s.edit(
        "".into(),
        Some(Set {
            restore_on_quit: false,
            id: "h".into(),
            name: "Hosts".into(),
            data: Data::Hosts {
                content: "127.0.0.1 local.test".into(),
            },
        }),
    )
    .unwrap();
    s.edit_profile("", Some(profile("p", &["keep"]))).unwrap();
    s.switch_profile("p", true).unwrap();
    for members in [["vip", "h", "dev"], ["dev", "h", "vip"]] {
        let mixed = profile("mixed", &members);
        assert!(s.edit_profile("", Some(mixed.clone())).is_err());
        s.config.profiles.push(mixed);
        s.config.store(&dir.path().join("config.json")).unwrap();
        let before = s.journal.clone();
        s.env.writes.set(0);
        s.hosts.requests.set(0);
        use crate::proxy::{ADD_CALLS, AUTH_CALLS, LISTEN_CALLS};
        AUTH_CALLS.set(0);
        ADD_CALLS.set(0);
        LISTEN_CALLS.set(0);
        s.hosts.cancel = true;
        assert!(s
            .switch_profile("mixed", true)
            .err()
            .unwrap()
            .contains("Proxy"));
        assert!(
            s.journal == before
                && s.owned.contains("keep")
                && s.selected_profile.as_deref() == Some("p")
        );
        assert_eq!((s.env.writes.get(), s.hosts.requests.get()), (0, 0));
        assert_eq!(
            (AUTH_CALLS.get(), ADD_CALLS.get(), LISTEN_CALLS.get()),
            (0, 0, 0)
        );
        for file in [
            "hosts-state.json",
            "switch-pending.json",
            "vip-192.0.2.1.pending",
        ] {
            assert!(!dir.path().join(file).exists());
        }
        s.edit_profile("mixed", None).unwrap();
    }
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
            restore_on_quit: false,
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

#[test]
fn audit_manual_reactivation_after_failed_profile_restore() {
    for confirm in [false, true] {
        let (_dir, mut s) = fixture();
        s.edit("".into(), Some(set("old", &[("X", "old")])))
            .unwrap();
        s.edit("".into(), Some(set("new", &[("Z", "new")])))
            .unwrap();
        s.edit_profile("", Some(profile("p", &["old"]))).unwrap();
        s.edit_profile("", Some(profile("q", &["new"]))).unwrap();
        s.switch_profile("p", true).unwrap();
        let t = s.switch_profile("q", true).unwrap().unwrap().token;
        s.env.fail = Some("Z".into());
        s.env.external_on_failure = Some("X".into());
        assert!(s.replace(t).is_err());
        assert_eq!(s.env.read("X").unwrap().as_deref(), Some("outside"));
        assert!(!s.journal.contains_key("old"));
        s.acknowledge(&s.interrupted().unwrap().unwrap().token)
            .unwrap();
        s.env.fail = None;
        s.env.write("X", None).unwrap();
        if confirm {
            s.edit("".into(), Some(set("manual", &[("X", "other")])))
                .unwrap();
            s.activate("manual").unwrap();
            let t = s.activate("old").unwrap().unwrap().token;
            s.replace(t).unwrap();
        } else {
            s.activate("old").unwrap();
        }
        assert_eq!(s.env.read("X").unwrap().as_deref(), Some("old"));
        if s.selected_profile.as_deref() == Some("p") {
            s.switch_profile("p", false).unwrap();
        }
        assert_eq!(
            s.env.read("X").unwrap().as_deref(),
            Some("old"),
            "profile OFF removed manually reactivated set"
        );
    }
}

// 복원된 값과 전환 기록이 달라진 뒤에도 무관한 요청은 처리할 수 있어야 한다.
fn interrupted_then_continue(retry_all: bool) {
    let (_home, mut session) = fixture();
    for (name, key) in [("alpha", "SRC"), ("beta", "DEST"), ("gamma", "OTHER")] {
        session
            .edit(String::new(), Some(set(name, &[(key, "active")])))
            .unwrap();
        session
            .edit_profile("", Some(profile(&format!("group-{name}"), &[name])))
            .unwrap();
    }
    session.switch_profile("group-alpha", true).unwrap();
    let change = session.switch_profile("group-beta", true).unwrap().unwrap();
    session.env.external_on_failure = Some("SRC".into());
    session.env.fail = Some("DEST".into());
    assert!(session.replace(change.token).is_err());
    let notice = session.interrupted().unwrap().unwrap();
    assert!(notice.affects("alpha") && notice.affects("beta"));
    session.acknowledge(&notice.token).unwrap();
    assert!(session.owned.is_empty() && session.journal.is_empty());
    session.env.fail = None;
    if retry_all {
        session.disable_all().unwrap();
    }
    assert!(session
        .switch_profile("group-gamma", true)
        .unwrap()
        .is_none());
    assert_eq!(session.env.read("SRC").unwrap().as_deref(), Some("outside"));
    assert_eq!(session.env.read("DEST").unwrap(), None);
    assert_eq!(
        session.env.read("OTHER").unwrap().as_deref(),
        Some("active")
    );
}

#[test]
fn regression_acknowledged_switch_releases_orphaned_ownership() {
    interrupted_then_continue(false);
}

#[test]
fn regression_global_retry_preserves_external_edit() {
    interrupted_then_continue(true);
}

fn active_pair() -> (tempfile::TempDir, Session<Fake>) {
    let (home, mut session) = fixture();
    let hosts = serde_json::from_value(serde_json::json!({
        "id":"gateway","name":"Gateway","kind":"hosts","content":"127.0.0.1 gateway.test"
    }))
    .unwrap();
    session.edit(String::new(), Some(hosts)).unwrap();
    session
        .edit_profile("", Some(profile("pair", &["dev", "gateway"])))
        .unwrap();
    session.switch_profile("pair", true).unwrap();
    assert_eq!(session.owned.len(), 2);
    (home, session)
}

#[test]
fn regression_duplicate_on_keeps_profile_membership() {
    let (home, mut session) = active_pair();
    let file = home.path().join("mock-hosts");
    let active = fs::read(&file).unwrap();
    assert!(session.activate("gateway").unwrap().is_none());
    assert_eq!(session.owned.len(), 2);
    assert_eq!(active, fs::read(&file).unwrap());
    session.switch_profile("pair", false).unwrap();
    assert_eq!(fs::read(file).unwrap(), b"127.0.0.1 localhost");
    assert!(session.journal.is_empty());
}

fn cancelled_release() -> (tempfile::TempDir, Session<Fake>) {
    let (home, mut session) = active_pair();
    session.hosts.auth = Default::default();
    session.hosts.cancel = true;
    assert!(session.disable_all().is_err());
    assert_eq!(session.owned, HashSet::from(["gateway".into()]));
    assert!(session.journal.is_empty());
    assert_eq!(session.snapshot(home.path()).unwrap().counts(), (0, 1));
    session.hosts.cancel = false;
    (home, session)
}

#[test]
fn regression_profile_plan_includes_cancelled_hosts() {
    let (_home, mut session) = cancelled_release();
    session
        .edit_profile("", Some(profile("variables", &["dev"])))
        .unwrap();
    let plan = session.switch_profile("variables", true).unwrap().unwrap();
    assert_eq!(plan.off, ["Gateway"]);
    session.replace(plan.token).unwrap();
    assert!(session.hosts.ids().unwrap().is_empty());
    assert_eq!(session.owned, HashSet::from(["dev".into()]));
}

#[test]
fn regression_second_disable_releases_remaining_hosts() {
    let (home, mut session) = cancelled_release();
    let writes = session.env.writes.get();
    session.disable_all().unwrap();
    assert_eq!(session.env.writes.get(), writes);
    assert!(session.hosts.ids().unwrap().is_empty());
    assert_eq!(session.snapshot(home.path()).unwrap().counts(), (0, 0));
}

fn transient_failure() -> (tempfile::TempDir, Session<Fake>) {
    let (home, mut session) = fixture();
    session
        .edit(String::new(), Some(set("local", &[("REGION", "local")])))
        .unwrap();
    session
        .edit_profile("", Some(profile("here", &["local"])))
        .unwrap();
    session.switch_profile("here", true).unwrap();
    session.env.fail = Some("REGION".into());
    assert!(session.disable_all().is_err());
    session.env.fail = None;
    (home, session)
}

#[test]
fn regression_profile_plan_includes_failed_variable_release() {
    let (_home, mut session) = transient_failure();
    session
        .edit_profile("", Some(profile("next", &["dev"])))
        .unwrap();
    let plan = session.switch_profile("next", true).unwrap().unwrap();
    assert_eq!(plan.off, ["local"]);
    session.replace(plan.token).unwrap();
    assert_eq!(session.env.read("REGION").unwrap(), None);
    assert!(session.journal.contains_key("dev"));
}

#[test]
fn regression_warning_clears_after_successful_restore() {
    let (home, mut session) = transient_failure();
    let view = session.snapshot(home.path()).unwrap();
    assert_eq!(view.counts(), (0, 1));
    assert_eq!(view.rows[1]["enabled"], true);
    assert_eq!(view.rows[1]["attention"], true);
    session.switch("local", false).unwrap();
    assert_eq!(session.snapshot(home.path()).unwrap().counts(), (0, 0));
}
