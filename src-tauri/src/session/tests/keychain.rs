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

#[test]
fn keychain_independent_consumers_collision_and_short_accounts() {
    let (_dir, mut s) = fixture();
    for field in ["", "   ", "bad\0key", "a\nb"] {
        assert!(s.edit("".into(), Some(entry("bad", field, None))).is_err());
        assert!(s
            .edit("".into(), Some(entry("bad", "test", Some(field))))
            .is_err());
    }
    s.edit("".into(), Some(entry("one", "test", None))).unwrap();
    s.secret("one", "test", Add).unwrap();
    let address = ("test".into(), "test".into());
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
    assert_eq!(
        s.vault
            .items
            .keys()
            .filter(|(service, _)| service == "test")
            .count(),
        2
    );
    s.edit("".into(), Some(entry("third", "한글.Db-key", Some("x"))))
        .unwrap();
    s.secret("third", "한글.Db-key", Add).unwrap();
    assert_eq!(s.vault.items[&address], owner);
    s.vault.items.insert(address, ("foreign".into(), 42));
    let before = s.vault.items.clone();
    for op in [Replace, Remove, Add] {
        assert!(s.secret("one", "test", op).is_err());
    }
    assert_eq!(s.vault.items, before);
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
    let target = ("test".to_string(), "test".to_string());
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
    assert_eq!(v["account"], "test");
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
