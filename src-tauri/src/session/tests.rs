use super::*;
use crate::{config::Variable, environment::Launchctl};
use std::{cell::RefCell, process::Command, rc::Rc};

#[derive(Clone, Default)]
struct Fake {
    values: Rc<RefCell<BTreeMap<String, String>>>,
    session: u32,
    fail: Option<String>,
    fail_after_write: std::cell::Cell<bool>,
    fail_read: std::cell::Cell<bool>,
}
impl Environment for Fake {
    fn session(&self) -> Result<String> {
        Ok(self.session.to_string())
    }
    fn read(&self, key: &str) -> Result<Option<String>> {
        if self.fail_read.replace(false) {
            return Err("조회 모의 실패".into());
        }
        Ok(self.values.borrow().get(key).cloned())
    }
    fn write(&self, key: &str, value: Option<&str>) -> Result<()> {
        if self.fail.as_deref() == Some(key) {
            return Err("모의 실패".into());
        }
        let mut data = self.values.borrow_mut();
        self.fail_read.set(self.fail_after_write.replace(false));
        if let Some(v) = value {
            data.insert(key.into(), v.into());
        } else {
            data.remove(key);
        }
        Ok(())
    }
}

fn set(id: &str, items: &[(&str, &str)]) -> Set {
    Set {
        id: id.into(),
        name: id.into(),
        data: Data::Environment {
            variables: items
                .iter()
                .map(|(k, v)| Variable::Plain {
                    key: k.to_string(),
                    value: v.to_string(),
                })
                .collect(),
        },
    }
}
fn fixture() -> (tempfile::TempDir, Session<Fake>) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    s.edit("".into(), Some(set("dev", &[("A", "dev"), ("B", "")])))
        .unwrap();
    (dir, s)
}
#[test]
fn read_failure_after_write_rechecks_and_rolls_back() {
    let (_dir, mut s) = fixture();
    s.env.fail_after_write.set(true);
    assert!(s.switch("dev", true).is_err());
    assert!(s.env.values.borrow().is_empty());
    assert!(!s.has_records());
}

#[test]
fn duplicate_and_external_unset() {
    let (_dir, mut s) = fixture();
    s.switch("dev", true).unwrap();
    s.switch("dev", true).unwrap();
    s.env.write("A", None).unwrap();
    assert!(s.switch("dev", false).is_err());
    assert_eq!(s.rows().unwrap()[0]["attention"], true);
    assert!(s.env.values.borrow().is_empty());
}

#[test]
fn preflight_and_partial_failure() {
    let (_dir, mut s) = fixture();
    s.env.write("B", Some("outside")).unwrap();
    assert!(s.switch("dev", true).is_err());
    assert_eq!(s.env.read("A").unwrap(), None);
    assert!(!s.has_records());
    s.env.write("B", None).unwrap();
    s.env.write("A", Some("")).unwrap();
    s.env.fail = Some("B".into());
    assert!(s.switch("dev", true).is_err());
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some(""));
    assert!(!s.has_records());
}

#[test]
fn restart_conflict_and_external_change() {
    let (dir, mut s) = fixture();
    s.edit("".into(), Some(set("qa", &[("B", "qa")]))).unwrap();
    s.switch("dev", true).unwrap();
    assert!(s.switch("qa", true).unwrap_err().contains("dev"));
    assert!(s.edit("dev".into(), None).is_err());
    let env = s.env.clone();
    assert!(Session::open(dir.path().into(), env.clone()).is_err());
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    assert_eq!(s.rows().unwrap()[0]["attention"], false);
    s.env.write("B", Some("qa")).unwrap();
    assert!(s.disable_all().is_err());
    assert_eq!(s.env.read("A").unwrap(), None);
    assert_eq!(s.env.read("B").unwrap().as_deref(), Some("qa"));
    assert_eq!(s.rows().unwrap()[0]["attention"], true);
    s.forget("dev").unwrap();
    assert!(!s.has_records());
}

#[test]
fn never_restore_into_new_login_or_after_unconfirmed_write() {
    for new_session in [true, false] {
        let (dir, mut s) = fixture();
        s.switch("dev", true).unwrap();
        if new_session {
            s.env.session += 1;
        } else {
            s.journal
                .get_mut("dev")
                .unwrap()
                .get_mut("A")
                .unwrap()
                .confirmed = false;
            s.persist().unwrap();
        }
        let env = s.env.clone();
        drop(s);
        let mut s = Session::open(dir.path().into(), env).unwrap();
        assert_eq!(s.rows().unwrap()[0]["attention"], true);
        assert!(s.switch("dev", false).is_err());
        assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
    }
}

#[test]
fn reject_secrets_and_invalid_hosts_before_saving() {
    let (_dir, mut s) = fixture();
    for k in [
        "MY_API_TOKEN",
        "SERVICE_PASSWORD",
        "API_KEY",
        "PATH",
        "DYLD_INSERT_LIBRARIES",
    ] {
        assert!(s.edit("".into(), Some(set("bad", &[(k, "fake")]))).is_err());
    }
    let mut host = set("host", &[]);
    host.data = Data::Hosts {
        content: "127.0.0.999 demo.test".into(),
    };
    assert!(s.edit("".into(), Some(host)).is_err());
    assert_eq!(s.rows().unwrap().len(), 1);
}

#[test]
#[ignore = "실제 Mac 로그인 세션의 임시 키 두 개만 사용"]
fn mac_session_round_trip() {
    let tag = String::from_utf8(Command::new("/usr/bin/uuidgen").output().unwrap().stdout)
        .unwrap()
        .trim()
        .replace('-', "");
    assert_eq!(tag.len(), 32);
    let a = format!("DEVSWITCH_P2_{tag}_A");
    let b = format!("DEVSWITCH_P2_{tag}_B");
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::open(dir.path().into(), Launchctl::default()).unwrap();
    s.env.session().unwrap();
    let plain = "local 'test' \"$1\"  ";
    for key in [&a, &b] {
        assert!(s.env.read(key).unwrap().is_none());
    }
    struct Cleanup<'a>([&'a str; 2], &'a str);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            for k in self.0 {
                if let Ok(Some(v)) = Launchctl::default().read(k) {
                    if v == self.1 || v.is_empty() || v == "p2-other" {
                        Launchctl::default().write(k, None).unwrap();
                    }
                }
                assert!(Launchctl::default().read(k).unwrap().is_none());
            }
        }
    }
    let _cleanup = Cleanup([&a, &b], plain);
    s.env.write(&a, Some("")).unwrap();
    s.edit("".into(), Some(set("test", &[(&a, plain), (&b, "")])))
        .unwrap();
    s.switch("test", true).unwrap();
    assert!(s.env.read(&a).unwrap().as_deref() == Some(plain));
    assert!(s.env.read(&b).unwrap().as_deref() == Some(""));
    drop(s);
    let mut s = Session::open(dir.path().into(), Launchctl::default()).unwrap();
    s.disable_all().unwrap();
    assert!(s.env.read(&a).unwrap().as_deref() == Some(""));
    assert!(s.env.read(&b).unwrap().is_none());
    s.switch("test", true).unwrap();
    s.env.write(&a, Some("p2-other")).unwrap();
    assert!(s.disable_all().is_err());
    assert!(s.env.read(&a).unwrap().as_deref() == Some("p2-other"));
    assert!(s.env.read(&b).unwrap().is_none());
}

#[test]
#[ignore = "일반 앱 빌드와 실제 Mac 로그인 세션 필요 · 임시 홈과 무작위 테스트 키만 사용"]
fn mac_new_zsh() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let dir = home.join("Library/Application Support/app.devswitch.demo/session");
    let mut s = Session::open(dir.clone(), Launchctl::default()).unwrap();
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/debug/bundle/macos/DevSwitch.app/Contents/MacOS/devswitch");
    // 테스트 러너 대신 실제 배포 바이너리를 임시 홈에서 실행한다.
    fs::copy(app, dir.join("zsh-bridge")).unwrap();
    fs::write(home.join(".zshrc"), include_bytes!("startup.zsh")).unwrap();
    let tag = String::from_utf8(Command::new("/usr/bin/uuidgen").output().unwrap().stdout)
        .unwrap()
        .trim()
        .replace('-', "");
    assert_eq!(tag.len(), 32);
    let key = format!("DEVSWITCH_P21_{tag}");
    assert!(s.env.read(&key).unwrap().is_none());
    const DEV: &str = "dev 'test' \"$1\" $(touch DANGER)  ";
    const QA: &str = "qa";
    struct Cleanup<'a>(&'a str);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let env = Launchctl::default();
            if matches!(env.read(self.0).unwrap().as_deref(), Some(DEV | QA | "")) {
                env.write(self.0, None).unwrap();
            }
            assert!(env.read(self.0).unwrap().is_none());
        }
    }
    let _cleanup = Cleanup(&key);
    let check = |inherited: Option<&str>, expected: Option<&str>| {
        let mut shell = Command::new("/bin/zsh");
        shell
            .current_dir(home)
            .env_clear()
            .env("HOME", home)
            .env("ZDOTDIR", home)
            .env("PROBE_KEY", &key);
        if let Some(v) = inherited {
            shell.env(&key, v);
        }
        let out = shell
            .args(["-lic", r#"/usr/bin/printenv "$PROBE_KEY""#])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(if expected.is_some() { 0 } else { 1 })
        );
        assert!(
            out.stdout
                == expected
                    .map(|v| format!("{v}\n"))
                    .unwrap_or_default()
                    .as_bytes()
        );
        assert!(!home.join("DANGER").exists());
    };
    for (id, value) in [("dev", DEV), ("qa", QA), ("empty", "")] {
        s.edit("".into(), Some(set(id, &[(&key, value)]))).unwrap();
    }
    check(None, None);
    s.switch("dev", true).unwrap();
    check(None, Some(DEV));
    check(Some("user"), Some("user"));
    s.switch("dev", false).unwrap();
    check(Some(DEV), None);
    s.switch("qa", true).unwrap();
    check(Some(DEV), Some(QA));
    s.disable_all().unwrap();
    check(Some(DEV), None);
    s.switch("empty", true).unwrap();
    check(None, Some(""));
    s.disable_all().unwrap();
    check(Some(""), None);
    s.env.write(&key, Some("")).unwrap();
    s.switch("dev", true).unwrap();
    check(Some(""), Some(DEV));
    s.disable_all().unwrap();
    check(Some(DEV), Some(""));
}

#[test]
fn hosts_and_environment_restore_independently() {
    let (_dir, mut s) = fixture();
    let mut host = set("host", &[]);
    host.data = Data::Hosts {
        content: "127.0.0.1 api.example.test".into(),
    };
    s.edit("".into(), Some(host.clone())).unwrap();
    s.switch("host", true).unwrap();
    s.switch("dev", true).unwrap();
    host.name = "new".into();
    s.edit("host".into(), Some(host)).unwrap();
    assert!(s.edit("host".into(), None).is_err());
    s.hosts.auth = crate::hosts::Authorization::default();
    s.hosts.cancel = true;
    assert!(s.disable_all().is_err());
    assert!(s.env.values.borrow().is_empty());
    assert!(s.has_records());
    assert_eq!(s.rows().unwrap()[1]["enabled"], true);
    assert!(s.rows().unwrap()[1]["message"].is_string());
    s.hosts.cancel = false;
    s.disable_all().unwrap();
    assert!(!s.has_records());
}

#[test]
fn releasing_owner_clears_stale_conflicts() {
    let (_dir, mut s) = fixture();
    s.edit("".into(), Some(set("qa", &[("A", "qa")]))).unwrap();
    for id in ["first", "second"] {
        let mut host = set(id, &[]);
        host.data = Data::Hosts {
            content: "127.0.0.1 api.example.test".into(),
        };
        s.edit("".into(), Some(host)).unwrap();
    }
    for (owner, blocked, index) in [("dev", "qa", 1usize), ("first", "second", 3)] {
        s.switch(owner, true).unwrap();
        assert!(s.switch(blocked, true).is_err());
        assert!(s.rows().unwrap()[index]["message"].is_string());
        s.switch(owner, false).unwrap();
        assert!(s.rows().unwrap()[index]["message"].is_null());
    }
}

fn secret_set(id: &str, reference: &str) -> Set {
    let mut draft = set(id, &[("REGION", "local")]);
    if let Data::Environment { variables } = &mut draft.data {
        variables.push(Variable::Keychain {
            key: "API_TOKEN".into(),
            secret_ref: reference.into(),
        });
    }
    draft
}

#[test]
fn keychain_scopes_same_key_to_one_set_and_preserves_other_items() {
    use secrets::Operation::*;
    let (dir, mut s) = fixture();
    s.vault.items.insert("unrelated".into(), 11);
    for id in ["first", "second"] {
        s.edit("".into(), Some(secret_set(id, ""))).unwrap();
        s.secret(id, "API_TOKEN", Add).unwrap();
        assert!(s.secret(id, "API_TOKEN", Add).is_err());
        assert!(s.switch(id, true).is_err());
    }
    assert!(s.env.values.borrow().is_empty());
    assert_eq!(s.vault.items.len(), 3);
    s.disable_all().unwrap();
    let mut renamed = secret_set("first", "");
    renamed.name = "renamed".into();
    s.edit("first".into(), Some(renamed)).unwrap();
    let snapshot = serde_json::to_string(&s.rows().unwrap()).unwrap();
    assert!(!snapshot.contains("secretRef"));
    assert_eq!(snapshot.matches("registered").count(), 2);
    assert!(s.edit("first".into(), None).is_err());
    assert!(s
        .edit("first".into(), Some(set("first", &[("A", "a")])))
        .is_err());
    s.secret("first", "API_TOKEN", Replace).unwrap();
    assert_eq!(s.vault.items.values().filter(|&&v| v == 2).count(), 1);
    s.secret("first", "API_TOKEN", Remove).unwrap();
    assert_eq!(s.vault.items.len(), 2);
    assert_eq!(s.vault.items["unrelated"], 11);
    assert_eq!(
        s.rows().unwrap()[2]["data"]["variables"][1]["state"],
        "registered"
    );
    s.edit("first".into(), None).unwrap();
    let vault = std::mem::take(&mut s.vault);
    drop(s);
    let mut reopened = Session::open(dir.path().into(), Fake::default()).unwrap();
    reopened.vault = vault;
    reopened.secret("second", "API_TOKEN", Remove).unwrap();
    assert_eq!(reopened.vault.items.len(), 1);
    assert_eq!(reopened.vault.items["unrelated"], 11);
}

#[test]
fn keychain_rejects_forged_references_denial_and_missing_replacement() {
    use secrets::Operation::*;
    let (_dir, mut s) = fixture();
    assert!(s
        .edit(
            "".into(),
            Some(secret_set("bad", &uuid::Uuid::new_v4().to_string()))
        )
        .is_err());
    s.edit("".into(), Some(secret_set("secret", ""))).unwrap();
    assert!(s.secret("secret", "REGION", Add).is_err());
    assert!(s.secret("dev", "API_TOKEN", Remove).is_err());
    s.secret("secret", "API_TOKEN", Add).unwrap();
    s.vault.denied = true;
    assert!(s.secret("secret", "API_TOKEN", Remove).is_err());
    assert_eq!(
        s.rows().unwrap()[1]["data"]["variables"][1]["state"],
        "unknown"
    );
    assert_eq!(s.vault.items.len(), 1);
    s.vault.denied = false;
    s.vault.items.clear();
    assert!(s.secret("secret", "API_TOKEN", Replace).is_err());
    assert_eq!(
        s.rows().unwrap()[1]["data"]["variables"][1]["state"],
        "missing"
    );
    s.secret("secret", "API_TOKEN", Remove).unwrap();
    assert_eq!(
        s.rows().unwrap()[1]["data"]["variables"][1]["state"],
        "empty"
    );
}

#[test]
fn keychain_addresses_are_stable_until_unregistered_and_never_switch() {
    use secrets::Operation::*;
    let (_dir, mut s) = fixture();
    for id in ["first", "second"] {
        let mut draft = secret_set(id, "");
        if let Data::Environment { variables } = &mut draft.data {
            variables.remove(0);
        }
        s.edit("".into(), Some(draft)).unwrap();
        assert!(s.switch(id, true).is_err());
        s.secret(id, "API_TOKEN", Add).unwrap();
    }
    let address =
        |s: &Session<Fake>| s.rows().unwrap()[1]["data"]["variables"][0]["account"].clone();
    let original = address(&s);
    assert_eq!(original.as_str().unwrap().len(), 64);
    assert_ne!(
        original,
        s.rows().unwrap()[2]["data"]["variables"][0]["account"]
    );
    assert!(s.switch("first", true).is_err());
    assert!(s.switch("first", false).is_err());
    s.disable_all().unwrap();
    assert!(!s.has_records());
    assert!(s.env.values.borrow().is_empty());
    s.secret("first", "API_TOKEN", Replace).unwrap();
    assert_eq!(address(&s), original);
    s.secret("first", "API_TOKEN", Remove).unwrap();
    assert!(address(&s).is_null());
    s.secret("first", "API_TOKEN", Add).unwrap();
    assert_ne!(address(&s), original);
}
