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
