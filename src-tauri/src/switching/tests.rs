use super::*;
use std::fs;
use Trial::*;

fn fixture() -> (tempfile::TempDir, Demo) {
    let dir = tempfile::tempdir().unwrap();
    let demo = Demo::open(dir.path().join("config.json")).unwrap();
    (dir, demo)
}

#[test]
fn independent_switches_conflicts_and_duplicate_requests() {
    let (_tmp, mut d) = fixture();
    d.switch("hosts-local", true, Normal).unwrap();
    d.switch("env-dev", true, Normal).unwrap();
    d.switch("env-dev", true, Normal).unwrap();
    assert!(d
        .switch("hosts-qa", true, Normal)
        .unwrap_err()
        .contains("api.devswitch.test"));
    let mut copy = d.find("env-dev").unwrap().clone();
    copy.id = "copy".into();
    d.edit(String::new(), Some(copy)).unwrap();
    assert!(d
        .switch("copy", true, Normal)
        .unwrap_err()
        .contains("DEVSWITCH_DEMO"));
    assert_eq!(d.active.len(), 2);
    d.switch("hosts-local", false, Normal).unwrap();
    d.switch("hosts-qa", true, Normal).unwrap();
    assert_eq!(d.values["env:DEVSWITCH_DEMO_LABEL"], "Local demo $1");
    assert_eq!(d.values["env:DEVSWITCH_DEMO_EMPTY"], "");
    d.disable_all().unwrap();
    assert!(d.values.is_empty());
}

#[test]
fn restore_missing_empty_and_existing_and_preserve_external() {
    let (_tmp, mut d) = fixture();
    d.values.insert("env:DEVSWITCH_DEMO_MODE".into(), "".into());
    d.values
        .insert("env:DEVSWITCH_DEMO_EMPTY".into(), "old".into());
    let initial = d.values.clone();
    assert!(d.switch("env-dev", true, Failure).is_err());
    assert_eq!(d.values, initial);
    assert!(d.active.is_empty());
    d.switch("env-dev", true, Normal).unwrap();
    d.switch("env-dev", false, Normal).unwrap();
    assert_eq!(d.values, initial);
    d.switch("env-dev", true, Normal).unwrap();
    d.switch("hosts-local", true, Normal).unwrap();
    d.values
        .insert("env:DEVSWITCH_DEMO_LABEL".into(), "outside".into());
    assert!(d.disable_all().is_err());
    assert_eq!(d.active.len(), 1);
    assert_eq!(d.values["env:DEVSWITCH_DEMO_LABEL"], "outside");
    assert!(d.rows().iter().any(|r| r.attention));
    assert!(d.switch("hosts-qa", true, External).is_err());
    assert_eq!(d.rows().iter().filter(|r| r.attention).count(), 2);
}

#[test]
fn restart_retains_edits_not_activation() {
    let (_tmp, mut d) = fixture();
    let mut set = d.find("hosts-local").unwrap().clone();
    d.switch(&set.id, true, Normal).unwrap();
    set.name = "renamed".into();
    d.edit(set.id.clone(), Some(set.clone())).unwrap();
    set.data = Data::Hosts {
        content: "::1 new.test".into(),
    };
    assert!(d.edit(set.id.clone(), Some(set.clone())).is_err());
    assert!(d.edit(set.id.clone(), None).is_err());
    let path = d.path.clone();
    drop(d);
    let mut reopened = Demo::open(path.clone()).unwrap();
    assert!(reopened.active.is_empty());
    assert_eq!(reopened.find(&set.id).unwrap().name, "renamed");
    reopened.edit(set.id.clone(), None).unwrap();
    assert!(Demo::open(path).unwrap().find(&set.id).is_err());
}

#[test]
fn locked_reference_never_reaches_view() {
    let (_tmp, mut d) = fixture();
    let id = "env-secret-example";
    assert!(d.switch(id, true, Normal).is_err());
    assert!(d.edit(id.into(), None).is_err());
    let json = serde_json::to_string(&d.rows()).unwrap();
    assert!(!json.contains("demo-secret-01") && !json.contains("secretRef"));
}

#[test]
fn invalid_config_is_not_overwritten_or_reseeded() {
    let (_tmp, d) = fixture();
    for raw in ["{", r#"{"version":2,"sets":[]}"#] {
        fs::write(&d.path, raw).unwrap();
        assert!(Demo::open(d.path.clone()).is_err());
        assert_eq!(fs::read_to_string(&d.path).unwrap(), raw);
    }
    fs::write(&d.path, r#"{"version":1,"sets":[]}"#).unwrap();
    assert!(Demo::open(d.path).unwrap().rows().is_empty());
}

#[test]
fn validation_and_canonical_aliases() {
    let (_tmp, mut d) = fixture();
    let mut host = d.find("hosts-qa").unwrap().clone();
    host.data = Data::Hosts {
        content: "# header\r\n::1\ta.test AUTH.DevSwitch.test. # alias".into(),
    };
    d.edit(host.id.clone(), Some(host.clone())).unwrap();
    d.switch("hosts-local", true, Normal).unwrap();
    assert!(d.switch(&host.id, true, Normal).is_err());
    for line in [
        "# BEGIN DEVSWITCH",
        "127.0.0.1 1.2.3.4",
        "::1 *.test",
        "::1 a:80",
        "::1 https://a",
        "bad ip",
        "::1 a A.",
    ] {
        host.data = Data::Hosts {
            content: format!("# header\n{line}"),
        };
        assert!(host.entries().unwrap_err().contains("2행"));
    }
    let mut env = d.find("env-dev").unwrap().clone();
    assert!(d.edit("".into(), Some(env.clone())).is_err());
    for (key, value) in [
        ("1bad", ""),
        ("bad-key", ""),
        ("A", "\0"),
        ("DEVSWITCH_DEMO_MODE", "dup"),
    ] {
        if let Data::Environment { variables } = &mut env.data {
            variables[0] = crate::config::Variable::Plain {
                key: key.into(),
                value: value.into(),
            };
            if value == "dup" {
                variables.push(variables[0].clone());
            }
        }
        assert!(env.entries().is_err());
    }
}

#[test]
fn external_config_edit_blocks_save() {
    let (_tmp, mut d) = fixture();
    let edited = r#"{"version":1,"sets":[]}"#;
    fs::write(&d.path, edited).unwrap();
    assert!(d.edit("hosts-local".into(), None).is_err());
    assert_eq!(fs::read_to_string(&d.path).unwrap(), edited);
    assert_eq!(d.rows().len(), 4);
}
