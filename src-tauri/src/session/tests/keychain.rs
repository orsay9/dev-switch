use super::*;
use secrets::Operation::*;

fn entry(id: &str, key: &str, account: Option<&str>) -> Set {
    serde_json::from_value(
        serde_json::json!({"id":id,"name":"로컬 개발","kind":"environment","variables":[
            {"source":"keychain","key":key,"secretRef":"","account":account}
        ]}),
    )
    .unwrap()
}

// v0.2.2~3에서 등록 의도를 저장한 직후의 설정을 재현한다.
pub(super) fn saved_named(s: &mut Session<Fake>, mut set: Set, account: Option<&str>) {
    let Data::Environment { variables } = &mut set.data else {
        panic!()
    };
    let Some(Variable::Keychain(secret)) = variables.last_mut() else {
        panic!()
    };
    secret.secret_ref = uuid::Uuid::new_v4().to_string();
    secret.format = Some(crate::config::SecretFormat::Named);
    secret.account = account.map(str::to_owned);
    s.config.sets.push(set);
    s.config.store(&s.path.join("config.json")).unwrap();
}

#[test]
fn keychain_new_addresses_use_login_and_protect_collisions() {
    let (dir, mut s) = fixture();
    s.edit("".into(), Some(entry("one", "TEST", None))).unwrap();
    let path = dir.path().join("config.json");
    let before = fs::read(&path).unwrap();
    let target = ("TEST".to_string(), "devuser".to_string());
    s.vault.items.insert(target.clone(), ("foreign".into(), 42));
    let untouched = s.vault.items.clone();
    let error = s.secret("one", "TEST", Add).unwrap_err();
    assert!(error.contains("키 이름"));
    assert_eq!(s.vault.items, untouched);
    assert_eq!(fs::read(&path).unwrap(), before);
    s.vault.items.remove(&target);
    s.secret("one", "TEST", Add).unwrap();
    assert!(s.vault.items.contains_key(&target));
    let v = &s.rows().unwrap()[1]["data"]["variables"][0];
    assert_eq!(v["label"], "TEST");
    assert_eq!(v["service"], "TEST");
    assert_eq!(v["account"], "devuser");
    assert!(v.get("customAccount").is_none());
    let persisted = fs::read(&path).unwrap();
    let vault = std::mem::take(&mut s.vault);
    drop(s);
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    s.vault = vault;
    s.secret("one", "TEST", Replace).unwrap();
    assert_eq!(s.vault.items[&target].1, 2);
    assert_eq!(fs::read(path).unwrap(), persisted);
}

#[test]
fn keychain_edits_cannot_retarget_saved_addresses() {
    let (dir, mut s) = fixture();
    for (id, account) in [
        ("default", None),
        ("custom", Some("x")),
        ("v024", Some("DevSwitch")),
    ] {
        saved_named(&mut s, entry(id, "TEST", None), account);
        s.secret(id, "TEST", Add).unwrap();
    }
    let before = s.vault.items.clone();
    let path = dir.path().join("config.json");
    let saved = fs::read(&path).unwrap();
    assert!(s
        .edit(
            "custom".into(),
            Some(entry("custom", "TEST", Some("other")))
        )
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), saved);
    for id in ["default", "custom", "v024"] {
        let mut draft = entry(id, "TEST", None);
        draft.name = format!("rename {id}");
        s.edit(id.into(), Some(draft)).unwrap();
    }
    assert_eq!(s.vault.items, before);
    let vault = std::mem::take(&mut s.vault);
    drop(s);
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    s.vault = vault;
    for (index, id, account) in [
        (1, "default", "TEST"),
        (2, "custom", "x"),
        (3, "v024", "DevSwitch"),
    ] {
        let row = &s.rows().unwrap()[index]["data"]["variables"][0];
        assert_eq!(row["account"], account);
        assert_eq!(row["state"], "registered");
        s.secret(id, "TEST", Replace).unwrap();
        assert_eq!(s.vault.items[&("TEST".into(), account.into())].1, 2);
    }
    s.secret("custom", "TEST", Remove).unwrap();
    assert_eq!(s.vault.items.len(), 2);
    assert_eq!(s.vault.items[&("TEST".into(), "TEST".into())].1, 2);
    s.secret("custom", "TEST", Add).unwrap();
    assert!(s
        .vault
        .items
        .contains_key(&("TEST".into(), "devuser".into())));
}

#[test]
fn keychain_independent_consumers_collision_and_short_accounts() {
    let (_dir, mut s) = fixture();
    for field in ["", "   ", "bad\0key", "a\nb"] {
        assert!(s.edit("".into(), Some(entry("bad", field, None))).is_err());
        assert!(s
            .edit("".into(), Some(entry("bad", "test", Some(field))))
            .is_err());
        let mut old = serde_json::json!({"version":1, "sets":[entry("saved","test",Some(field))]});
        old["sets"][0]["variables"][0]["secretRef"] = "unregistered".into();
        assert!(Config::parse(&old.to_string()).is_err());
    }
    s.edit("".into(), Some(entry("one", "test", None))).unwrap();
    s.secret("one", "test", Add).unwrap();
    let address = ("test".into(), "devuser".into());
    let owner = s.vault.items[&address].clone();
    // 모의 소비자는 설정과 UUID를 모른 채 속성으로만 조회한다.
    assert_eq!(
        s.vault
            .items
            .iter()
            .filter(|((service, _), _)| service == "test")
            .collect::<Vec<_>>(),
        vec![(&address, &owner)]
    );
    assert_eq!(s.vault.items.get(&address), Some(&owner));
    let view = s.rows().unwrap();
    assert_eq!(view[1]["data"]["variables"][0]["label"], "test");
    s.edit("".into(), Some(entry("two", "test", None))).unwrap();
    assert!(s.secret("two", "test", Add).is_err());
    s.edit("two".into(), Some(entry("two", "test", Some("x"))))
        .unwrap();
    s.secret("two", "test", Add).unwrap();
    saved_named(&mut s, entry("old", "test", None), Some("x"));
    assert!(s.secret("old", "test", Add).is_err());
    assert!(s.vault.items.contains_key(&("test".into(), "x".into())));
    assert_eq!(
        s.vault
            .items
            .keys()
            .filter(|(service, _)| service == "test")
            .count(),
        2
    );
    s.edit("".into(), Some(entry("third", "한글.Db-key", None)))
        .unwrap();
    s.secret("third", "한글.Db-key", Add).unwrap();
    assert!(s
        .vault
        .items
        .contains_key(&("한글.Db-key".into(), "devuser".into())));
    assert_eq!(s.vault.items[&address], owner);
    s.vault.items.insert(address, ("foreign".into(), 42));
    let before = s.vault.items.clone();
    for op in [Replace, Remove, Add] {
        assert!(s.secret("one", "test", op).is_err());
    }
    assert_eq!(s.vault.items, before);
}

#[test]
fn different_accounts_cannot_reuse_a_key_within_one_set() {
    let (_dir, mut s) = fixture();
    let mut draft = entry("one", "TEST", Some("first"));
    let Data::Environment { variables } = &mut draft.data else {
        panic!()
    };
    let Variable::Keychain(mut duplicate) = variables[0].clone() else {
        panic!()
    };
    duplicate.account = Some("second".into());
    variables.push(Variable::Keychain(duplicate));
    assert!(s.edit("".into(), Some(draft)).unwrap_err().contains("중복"));
    assert!(s.vault.items.is_empty());
}

#[test]
fn keychain_draft_account_survives_restart_but_not_unregister() {
    let (dir, mut s) = fixture();
    s.edit("".into(), Some(entry("one", "test", Some("custom"))))
        .unwrap();
    drop(s);
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    assert_eq!(
        s.rows().unwrap()[1]["data"]["variables"][0]["account"],
        "custom"
    );
    assert!(s
        .change_secret("one", "test", Add, Some("override".into()))
        .is_err());
    s.secret("one", "test", Add).unwrap();
    assert!(s
        .vault
        .items
        .contains_key(&("test".into(), "custom".into())));
    s.secret("one", "test", Remove).unwrap();
    assert!(s.rows().unwrap()[1]["data"]["variables"][0]["account"].is_null());
    s.secret("one", "test", Add).unwrap();
    assert!(s
        .vault
        .items
        .contains_key(&("test".into(), "devuser".into())));
}

#[test]
fn keychain_v023_interrupted_migration_retries_at_the_saved_address() {
    for account in [None, Some("other"), Some("DevSwitch")] {
        let (dir, mut s) = fixture();
        let mut pending = entry("one", "test", account);
        let Data::Environment { variables } = &mut pending.data else {
            panic!()
        };
        let Variable::Keychain(secret) = &mut variables[0] else {
            panic!()
        };
        secret.previous_ref = Some(uuid::Uuid::new_v4().to_string());
        saved_named(&mut s, pending, account);
        drop(s);
        let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
        let row = &s.rows().unwrap()[1]["data"]["variables"][0];
        let old = (
            "app.devswitch.demo.secret.v1".into(),
            row["previous"]["account"].as_str().unwrap().to_owned(),
        );
        s.vault
            .items
            .insert(old.clone(), ("DevSwitch:v1:test".into(), 1));
        let address = account.unwrap_or("test");
        assert_eq!(row["migrationAccount"], address);
        let before = s.config.clone();
        assert!(s
            .change_secret("one", "test", Migrate, Some("retarget".into()))
            .is_err());
        s.secret("one", "test", Migrate).unwrap();
        assert!(s.config == before);
        assert_eq!(s.vault.items.len(), 2);
        assert!(s.vault.items.contains_key(&("test".into(), address.into())));
        assert_eq!(s.vault.items[&old].1, 1);
    }
}

#[test]
fn keychain_migration_keeps_legacy_until_separate_authentication() {
    let (dir, mut s) = fixture();
    let mut old = entry("one", "test", None);
    let Variable::Keychain(item) = (match &mut old.data {
        Data::Environment { variables } => &mut variables[0],
        _ => panic!(),
    }) else {
        panic!()
    };
    item.secret_ref = uuid::Uuid::new_v4().to_string();
    s.config.sets.push(old);
    let path = dir.path().join("config.json");
    s.config.store(&path).unwrap();
    let before = s.config.clone();
    let account = s.rows().unwrap()[1]["data"]["variables"][0]["account"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(account.len(), 64);
    let legacy = ("app.devswitch.demo.secret.v1".into(), account);
    s.vault
        .items
        .insert(legacy.clone(), ("DevSwitch:v1:test".into(), 1));
    s.secret("one", "test", Replace).unwrap();
    assert_eq!(
        s.rows().unwrap()[1]["data"]["variables"][0]["migrationAccount"],
        "devuser"
    );
    let target = ("test".to_string(), "devuser".to_string());
    s.vault.items.insert(target.clone(), ("foreign".into(), 99));
    assert!(s.secret("one", "test", Migrate).is_err());
    assert_eq!(s.vault.items.remove(&target).unwrap().1, 99);
    for error in [-2, -4, -5, -6] {
        s.vault.auth_error = Some(error);
        assert!(s.secret("one", "test", Migrate).is_err());
        assert!(Config::read(&path).unwrap() == before);
        assert_eq!(s.vault.items.len(), 1);
    }
    s.vault.auth_error = None;
    // 설정이 바뀌어 등록 의도를 기록하지 못하면 Keychain에 쓰지 않는다.
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, b"{}").unwrap();
    assert!(s.secret("one", "test", Migrate).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"{}");
    assert_eq!(s.vault.items.len(), 1);
    fs::write(&path, bytes).unwrap();
    // 생성 성공 후 메타데이터 조회 불가. 두 참조를 보존하고 재시작한다.
    s.vault.add_unverified = true;
    assert!(s.secret("one", "test", Migrate).is_err());
    let intent = Config::read(&path).unwrap();
    assert!(intent != before);
    let vault = std::mem::take(&mut s.vault);
    drop(s);
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    s.vault = vault;
    s.vault.add_unverified = false;
    assert!(s.secret("one", "test", Add).is_err());
    assert_eq!(
        s.rows().unwrap()[1]["data"]["variables"][0]["previous"]["account"],
        legacy.1
    );
    s.secret("one", "test", Migrate).unwrap();
    assert!(Config::read(&path).unwrap() == intent);
    let vault = std::mem::take(&mut s.vault);
    drop(s);
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    s.vault = vault;
    assert!(s.secret("one", "test", Migrate).is_err());
    assert_eq!(s.vault.items[&legacy].1, 2);
    let v = &s.rows().unwrap()[1]["data"]["variables"][0];
    assert_eq!(v["previous"]["account"], legacy.1);
    assert_eq!(v["account"], "devuser");
    let new = s.vault.items.remove(&target).unwrap();
    assert!(s.secret("one", "test", Retire).is_err());
    s.vault.auth_error = Some(-2);
    assert!(s.secret("one", "test", Add).is_err());
    assert!(s.secret("one", "test", Migrate).is_err());
    s.vault.items.insert(target.clone(), new.clone());
    assert!(s.secret("one", "test", Retire).is_err());
    assert_eq!(s.vault.items.len(), 2);
    s.vault.auth_error = None;
    s.secret("one", "test", Retire).unwrap();
    assert_eq!(s.vault.items.get(&target), Some(&new));
    assert!(!s.vault.items.contains_key(&legacy));
}

fn check_rollback(previous: &str) {
    let (home, mut session) = fixture();
    let config = home.path().join("config.json");
    let legacy = serde_json::from_value(serde_json::json!({
        "kind":"environment","id":"vault","name":"Vault",
        "variables":[{"key":"SERVICE","source":"keychain","secretRef":uuid::Uuid::new_v4().to_string()}]
    })).unwrap();
    session.config.sets.push(legacy);
    session.config.store(&config).unwrap();
    let original = session.rows().unwrap()[1]["data"]["variables"][0].clone();
    let old = (
        original["service"].as_str().unwrap().to_owned(),
        original["account"].as_str().unwrap().to_owned(),
    );
    session
        .vault
        .items
        .insert(old.clone(), ("DevSwitch:v1:SERVICE".into(), 1));
    session
        .change_secret("vault", "SERVICE", Migrate, Some("custom".into()))
        .unwrap();
    let active = ("SERVICE".into(), "custom".into());
    assert!(session.vault.items.contains_key(&active));
    match previous {
        "registered" => {
            session.secret("vault", "SERVICE", Remove).unwrap();
            assert_eq!(session.vault.items.len(), 1);
            assert!(session.vault.items.contains_key(&old));
            assert_eq!(
                session.rows().unwrap()[1]["data"]["variables"][0]["account"],
                original["account"]
            );
            return;
        }
        "missing" => {
            session.vault.items.remove(&old);
        }
        "unknown" => session.vault.items.get_mut(&old).unwrap().0 = "unrelated".into(),
        _ => unreachable!(),
    }
    assert_eq!(
        session.rows().unwrap()[1]["data"]["variables"][0]["previous"]["state"],
        previous
    );
    let before = session.vault.items.clone();
    let saved = fs::read(&config).unwrap();
    assert!(session.secret("vault", "SERVICE", Remove).is_err());
    assert_eq!(session.vault.items, before);
    assert_eq!(fs::read(config).unwrap(), saved);
}

#[test]
fn regression_rollback_retains_verified_legacy_entry() {
    check_rollback("registered");
}

#[test]
fn regression_rollback_blocks_missing_legacy_entry() {
    check_rollback("missing");
}

#[test]
fn regression_rollback_blocks_foreign_legacy_entry() {
    check_rollback("unknown");
}

#[test]
fn regression_foreign_replacement_blocks_set_deletion() {
    let (_home, mut session) = fixture();
    session
        .edit(
            String::new(),
            Some(entry("vault", "SERVICE", Some("client"))),
        )
        .unwrap();
    session.secret("vault", "SERVICE", Add).unwrap();
    session.vault.items.values_mut().next().unwrap().0 = "external".into();
    let before = session.vault.items.clone();
    assert!(session.secret("vault", "SERVICE", Remove).is_err());
    assert!(session.edit("vault".into(), None).is_err());
    assert_eq!(session.vault.items, before);
    assert_eq!(
        session.rows().unwrap()[1]["data"]["variables"][0]["state"],
        "unknown"
    );
}
