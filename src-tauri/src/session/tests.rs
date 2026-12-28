use super::*;
use crate::{config::Variable, environment::Launchctl};
use std::{cell::RefCell, process::Command, rc::Rc};

mod profiles;
mod quit;
mod replacement;

#[derive(Clone, Default)]
pub(super) struct Fake {
    values: Rc<RefCell<BTreeMap<String, String>>>,
    session: u32,
    fail: Option<String>,
    external_on_failure: Option<String>,
    fail_after_write: std::cell::Cell<bool>,
    fail_read: std::cell::Cell<bool>,
    writes: std::cell::Cell<usize>,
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
        self.writes.set(self.writes.get() + 1);
        if self.fail.as_deref() == Some(key) {
            if let Some(other) = &self.external_on_failure {
                self.values
                    .borrow_mut()
                    .insert(other.clone(), "outside".into());
            }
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

impl Session<Fake> {
    fn rows(&self) -> Result<Vec<serde_json::Value>> {
        Ok(self.snapshot(&self.path)?.rows)
    }
}

pub(super) fn set(id: &str, items: &[(&str, &str)]) -> Set {
    Set {
        restore_on_quit: false,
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
fn order_persists_without_changing_active_sets_or_overwriting_external_edits() {
    let (dir, mut s) = fixture();
    s.edit("".into(), Some(set("qa", &[("C", "test")])))
        .unwrap();
    s.switch("dev", true).unwrap();
    s.move_set("qa", "dev").unwrap();
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    let rows = s.rows().unwrap();
    assert_eq!(rows[0]["id"], "qa");
    assert_eq!(rows[1]["enabled"], true);
    s.switch("dev", false).unwrap();
    assert!(s.env.values.borrow().is_empty());
    let path = dir.path().join("config.json");
    let external = r#"{"version":1,"sets":[]}"#;
    std::fs::write(&path, external).unwrap();
    assert!(s.move_set("dev", "qa").is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), external);
    assert_eq!(s.rows().unwrap()[0]["id"], "qa");
}

#[test]
fn retired_forward_is_inert_and_old_proxy_stays_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    crate::config::write_fixture(&path,r#"{"version":1,"sets":[
        {"id":"old","name":"old","kind":"tcp","port":18080,"target":"127.0.0.1:8080"},
        {"id":"proxy","name":"proxy","kind":"proxy","program":"client.a","vip":"db.example.test","port":3306,"target":"192.0.2.10:13306"}
    ]}"#).unwrap();
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    let rows = s.rows().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["data"]["allPrograms"], false);
    assert!(s.switch("old", true).is_err());
    assert!(!s.has_records());
    s.edit("".into(), Some(set("new", &[("REGION", "local")])))
        .unwrap();
    assert!(s.move_set("old", "new").is_err());
    s.move_set("new", "proxy").unwrap();
    assert!(std::fs::read_to_string(path)
        .unwrap()
        .contains("127.0.0.1:8080"));
}

#[test]
fn proxy_drafts_scope_conflicts_and_never_enable_a_listener() {
    let (_dir, mut session) = fixture();
    let rule = |program: &str, vip: &str, port| Set {
        restore_on_quit: false,
        id: "draft".into(),
        name: "draft".into(),
        data: Data::Proxy {
            all_programs: false,
            program: program.into(),
            vip: vip.into(),
            port,
            target: "192.0.2.10:13306".parse().unwrap(),
        },
    };
    let draft = rule("com.example.client", "DB.Example.test.", 3306);
    let key = draft.proxy_rule().unwrap();
    assert_eq!(
        key,
        rule("com.example.client", "db.example.test", 3306)
            .proxy_rule()
            .unwrap()
    );
    assert_ne!(
        key,
        rule("com.example.other", "db.example.test", 3306)
            .proxy_rule()
            .unwrap()
    );
    assert_ne!(
        key,
        rule("com.example.client", "db.example.test", 3307)
            .proxy_rule()
            .unwrap()
    );
    assert!(rule("com.example.client", "192.0.2.9", 3306)
        .proxy_rule()
        .is_ok());
    assert!(rule("*", "192.0.2.9", 3306).proxy_rule().is_err());
    assert!(rule("com.example.client", "*.test", 3306)
        .proxy_rule()
        .is_err());
    assert!(session.edit("".into(), Some(draft)).is_err());
    assert!(session.switch("draft", true).is_err());
    assert!(!session.has_records());
    assert!(session.env.values.borrow().is_empty());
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
fn partial_off_retries_only_unresolved_keys_after_restart() {
    let (dir, mut s) = fixture();
    s.env.write("A", Some("")).unwrap();
    s.switch("dev", true).unwrap();
    s.env.fail = Some("A".into());
    assert!(s.disable_all().is_err());
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
    assert_eq!(s.env.read("B").unwrap(), None);
    assert_eq!(s.journal["dev"].len(), 1);
    assert!(s.journal["dev"].contains_key("A"));
    s.env.write("B", Some("manual")).unwrap();
    s.env.fail = None;
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    assert_eq!(s.snapshot(dir.path()).unwrap().counts(), (0, 1));
    s.env.writes.set(0);
    s.disable_all().unwrap();
    s.disable_all().unwrap();
    assert_eq!(s.env.writes.get(), 1);
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some(""));
    assert_eq!(s.env.read("B").unwrap().as_deref(), Some("manual"));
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
fn reject_execution_controls_and_invalid_hosts_before_saving() {
    let (_dir, mut s) = fixture();
    for k in [
        "PATH",
        "home",
        "SHELL",
        "USER",
        "TMPDIR",
        "ENV",
        "BASH_ENV",
        "ZDOTDIR",
        "JAVA_TOOL_OPTIONS",
        "JDK_JAVA_OPTIONS",
        "_JAVA_OPTIONS",
        "NODE_OPTIONS",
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
    let dir = home.join("Library/Application Support/io.github.orsay9.devswitch/session");
    let mut s = Session::open(dir.clone(), Launchctl::default()).unwrap();
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/debug/bundle/macos/DevSwitch.app/Contents/MacOS/devswitch");
    // 테스트 러너 대신 실제 배포 바이너리를 임시 홈에서 실행한다.
    fs::copy(app, dir.join("zsh-bridge")).unwrap();
    fs::write(
        home.join(".zshrc"),
        zsh::test_block(&fs::read(dir.join("zsh-bridge")).unwrap()),
    )
    .unwrap();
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
fn hosts_manual_conflict_does_not_lock_unrelated_sets() {
    let (dir, mut s) = fixture();
    let host = |id: &str, addr: &str| Set {
        restore_on_quit: false,
        id: id.into(),
        name: id.into(),
        data: Data::Hosts {
            content: format!("{addr} {id}.example.test"),
        },
    };
    for id in ["a", "b", "c"] {
        s.edit("".into(), Some(host(id, "127.0.0.1"))).unwrap();
    }
    s.switch("a", true).unwrap();
    s.switch("c", true).unwrap();
    let file = dir.path().join("mock-hosts");
    let original = fs::read_to_string(&file).unwrap();
    let external = format!("::1 alias A.example.TEST.\n{original}");
    fs::write(&file, &external).unwrap();
    let record = dir.path().join("hosts-state.json");
    let saved = fs::read(&record).unwrap();

    assert!(s.edit("a".into(), None).is_err());
    s.edit("b".into(), Some(host("b", "127.0.0.2"))).unwrap();
    let rows = s.rows().unwrap();
    assert_eq!(rows[1]["attention"], true);
    assert!(rows[1]["message"]
        .as_str()
        .unwrap()
        .contains("a.example.test"));
    assert_eq!(rows[1]["editLocked"], true);
    assert_eq!(rows[2]["attention"], false);
    assert_eq!(rows[2]["editLocked"], false);
    assert_eq!(rows[3]["attention"], false);
    assert_eq!(rows[3]["editLocked"], true);
    s.edit("b".into(), None).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), external);
    assert_eq!(fs::read(&record).unwrap(), saved);
    s.switch("a", false).unwrap();
    s.disable_all().unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "::1 alias A.example.TEST.\n127.0.0.1 localhost"
    );
}

#[test]
fn hosts_missing_record_protects_the_last_set_across_restart() {
    let (dir, mut s) = fixture();
    let mut host = set("host", &[]);
    host.data = Data::Hosts {
        content: "127.0.0.1 api.example.test".into(),
    };
    s.edit("".into(), Some(host.clone())).unwrap();
    s.switch("host", true).unwrap();
    let file = dir.path().join("mock-hosts");
    let original = fs::read(&file).unwrap();
    let record = dir.path().join("hosts-state.json");
    fs::remove_file(&record).unwrap();

    host.name = "renamed".into();
    s.edit("host".into(), Some(host.clone())).unwrap();
    let config = dir.path().join("config.json");
    let saved = fs::read(&config).unwrap();
    host.data = Data::Hosts {
        content: "127.0.0.2 api.example.test".into(),
    };
    assert!(s.edit("host".into(), Some(host)).is_err());
    assert!(s.edit("host".into(), None).is_err());
    assert_eq!(fs::read(&config).unwrap(), saved);
    drop(s);

    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    let snapshot = s.snapshot(dir.path()).unwrap();
    assert_eq!(snapshot.rows[1]["attention"], true);
    assert_eq!(snapshot.rows[1]["editLocked"], true);
    assert!(snapshot.hosts_error.is_none());
    assert!(s.edit("host".into(), None).is_err());
    assert_eq!(fs::read(&config).unwrap(), saved);
    s.switch("dev", true).unwrap();
    assert!(s.disable_all().unwrap_err().contains("Hosts"));
    assert!(s.env.values.borrow().is_empty());
    assert_eq!(fs::read(&file).unwrap(), original);
    assert!(!record.exists());
}

#[test]
fn hosts_without_sets_still_checks_the_file_on_disable_all() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    let file = dir.path().join("mock-hosts");
    let record = dir.path().join("hosts-state.json");
    let clean = fs::read(&file).unwrap();
    let snapshot = s.snapshot(dir.path()).unwrap();
    assert!(snapshot.rows.is_empty());
    assert!(snapshot.hosts_error.is_none());
    s.disable_all().unwrap();
    assert_eq!(fs::read(&file).unwrap(), clean);
    assert!(!record.exists());
    drop(s);

    let original =
        b"127.0.0.1 localhost\n# BEGIN DEVSWITCH\n::1 api.example.test\n# END DEVSWITCH\n";
    fs::write(&file, original).unwrap();
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    let snapshot = s.snapshot(dir.path()).unwrap();
    assert!(snapshot.rows.is_empty());
    let warning = snapshot.hosts_error.unwrap();
    assert!(warning.contains("소유 기록"));
    assert_eq!(s.disable_all().unwrap_err(), warning);
    s.edit("".into(), Some(set("dev", &[("A", "dev")])))
        .unwrap();
    s.switch("dev", true).unwrap();
    assert_eq!(s.disable_all().unwrap_err(), warning);
    assert!(s.env.values.borrow().is_empty());
    assert_eq!(
        s.snapshot(dir.path()).unwrap().hosts_error.unwrap(),
        warning
    );
    assert_eq!(fs::read(&file).unwrap(), original);
    assert!(!record.exists());
    fs::write(&file, clean).unwrap();
    assert!(s.snapshot(dir.path()).unwrap().hosts_error.is_none());
    s.disable_all().unwrap();
}

#[test]
fn last_off_verification_without_hosts_sets_still_retries_and_restores_environment() {
    let (dir, mut s) = fixture();
    let record = dir.path().join("hosts-state.json");
    let pending =
        br#"{"current":{"ids":[],"separator":false,"hash":""},"verify":true,"pending":null}"#;
    crate::config::write_fixture(&record, pending).unwrap();
    s.switch("dev", true).unwrap();
    s.hosts.cancel = true;
    assert!(s.disable_all().is_err());
    assert!(s.env.values.borrow().is_empty());
    assert_eq!(fs::read(&record).unwrap(), pending);
    drop(s);

    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    let warning = s.snapshot(dir.path()).unwrap().hosts_error.unwrap();
    assert!(warning.contains("권한") && warning.contains("백업"));
    s.disable_all().unwrap();
    assert!(s.snapshot(dir.path()).unwrap().hosts_error.is_none());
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
        variables.push(Variable::Keychain(crate::config::Secret {
            key: "API_TOKEN".into(),
            secret_ref: reference.into(),
            account: None,
            format: None,
            previous_ref: None,
        }));
    }
    draft
}

#[test]
fn keychain_scopes_same_key_to_one_set_and_preserves_other_items() {
    use secrets::Operation::*;
    let (dir, mut s) = fixture();
    let unrelated = ("another".to_owned(), "API_TOKEN".to_owned());
    s.vault
        .items
        .insert(unrelated.clone(), ("external".into(), 11));
    for id in ["first", "second"] {
        let draft = secret_set(id, "");
        if id == "second" {
            keychain::saved_named(&mut s, draft, Some("dev-user"));
        } else {
            s.edit("".into(), Some(draft)).unwrap();
        }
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
    assert_eq!(s.vault.items.values().filter(|v| v.1 == 2).count(), 1);
    s.secret("first", "API_TOKEN", Remove).unwrap();
    assert_eq!(s.vault.items.len(), 2);
    assert_eq!(s.vault.items[&unrelated].1, 11);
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
    assert_eq!(reopened.vault.items[&unrelated].1, 11);
}

#[test]
fn keychain_auth_errors_preserve_the_item_and_saved_reference_until_retry() {
    use secrets::Operation::*;
    let (dir, mut s) = fixture();
    s.edit("".into(), Some(secret_set("vault", ""))).unwrap();
    s.vault.auth_error = Some(-4);
    s.secret("vault", "API_TOKEN", Add).unwrap();
    let path = dir.path().join("config.json");
    let config = fs::read(&path).unwrap();
    let items = s.vault.items.clone();
    for (code, message) in [
        (-2, "취소"),
        (-4, "사용할 수 없"),
        (-5, "실패"),
        (-6, "바뀌었"),
    ] {
        s.vault.auth_error = Some(code);
        for op in [Replace, Remove] {
            assert!(s
                .secret("vault", "API_TOKEN", op)
                .unwrap_err()
                .contains(message));
            assert!(s.vault.items == items && fs::read(&path).unwrap() == config);
            assert_eq!(
                s.rows().unwrap()[1]["data"]["variables"][1]["state"],
                "registered"
            );
        }
    }
    s.vault.auth_error = None;
    s.secret("vault", "API_TOKEN", Replace).unwrap();
    assert!(fs::read(&path).unwrap() == config);
    s.vault.items.clear();
    s.vault.auth_error = Some(-2);
    assert!(s.secret("vault", "API_TOKEN", Remove).is_err());
    assert!(fs::read(&path).unwrap() == config);
    s.vault.auth_error = None;
    s.secret("vault", "API_TOKEN", Remove).unwrap();
    assert_eq!(
        s.rows().unwrap()[1]["data"]["variables"][1]["state"],
        "empty"
    );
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
        if id == "second" {
            keychain::saved_named(&mut s, draft, Some("dev-user"));
        } else {
            s.edit("".into(), Some(draft)).unwrap();
        }
        assert!(s.switch(id, true).is_err());
        s.secret(id, "API_TOKEN", Add).unwrap();
    }
    let address =
        |s: &Session<Fake>| s.rows().unwrap()[1]["data"]["variables"][0]["account"].clone();
    let original = address(&s);
    assert_eq!(original, "DevSwitch");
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
    assert_eq!(address(&s), original);
}

#[test]
fn retired_proxy_does_not_bind_or_write_markers() {
    let (dir, mut s) = legacy_fixture();
    let mut copy = s.find("vip").unwrap().clone();
    copy.id = "new".into();
    assert!(s.duplicate("vip", copy.clone()).is_err());
    assert!(s.edit("".into(), Some(copy.clone())).is_err());
    copy.id = "dev".into();
    assert!(s.edit("dev".into(), Some(copy)).is_err());
    assert!(s.edit("vip".into(), None).is_err());
    assert!(s.activate("vip").is_err());
    assert!(s.switch("vip", true).is_err());
    assert!(!dir.path().join("vip-192.0.2.1.pending").exists());
    assert!(!s.has_records());
    assert_eq!(s.snapshot(dir.path()).unwrap().counts(), (0, 0));
    s.check_vips(false).unwrap();
}

fn legacy_fixture() -> (tempfile::TempDir, Session<Fake>) {
    let (dir, mut s) = fixture();
    s.config.sets.push(Set {
        restore_on_quit: false,
        id: "vip".into(),
        name: "VIP".into(),
        data: Data::Proxy {
            all_programs: true,
            program: String::new(),
            vip: "192.0.2.1".into(),
            port: 3306,
            target: "127.0.0.1:13306".parse().unwrap(),
        },
    });
    s.config.store(&dir.path().join("config.json")).unwrap();
    (dir, s)
}

#[test]
fn session_directory_is_private_and_rejects_links_and_duplicate_instances() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("session");
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let alias = root.path().join("alias");
    symlink(&path, &alias).unwrap();
    assert!(Session::open(alias, Fake::default()).is_err());
    assert!(!path.join("config.json").exists());
    let session = Session::open(path.clone(), Fake::default()).unwrap();
    for item in [&path, &path.join("config.json")] {
        assert_eq!(fs::metadata(item).unwrap().permissions().mode() & 0o077, 0);
    }
    assert!(Session::open(path.clone(), Fake::default()).is_err());
    drop(session);
    assert!(Session::open(path, Fake::default()).is_ok());
}

#[test]
fn explicit_plain_variables_round_trip_without_name_or_content_filters() {
    let (dir, mut s) = fixture();
    let items = [
        ("DB_PASSWORD", "example-only"),
        ("JWT_TOKEN_EXPIRATION", "3600"),
        ("GOOGLE_APPLICATION_CREDENTIALS", "/example/account.json"),
        ("AWS_ACCESS_KEY_ID", "sample-id"),
        ("apiKey", "placeholder"),
        ("DB_PWD", "test-only"),
        ("HEADER", "Bearer simulated-only-42"),
        ("URL", "https://user:placeholder@example.test"),
        (
            "CERT",
            "-----BEGIN PRIVATE KEY-----\nexample only\n-----END PRIVATE KEY-----",
        ),
    ];
    s.edit("".into(), Some(set("plain", &items))).unwrap();
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    let snapshot = serde_json::to_string(&s.rows().unwrap()).unwrap();
    for (_, value) in items {
        assert!(!snapshot.contains(value));
    }
    assert_eq!(s.rows().unwrap()[1]["attention"], false);
    s.switch("plain", true).unwrap();
    for (key, value) in items {
        assert_eq!(s.env.read(key).unwrap().as_deref(), Some(value));
    }
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    s.disable_all().unwrap();
    assert!(s.env.values.borrow().is_empty());
}

#[test]
fn keep_plain_resolves_only_existing_plain_keys_in_the_same_set() {
    let (dir, mut s) = fixture();
    let original = "line 1\r\nline 2";
    s.edit(
        "".into(),
        Some(set(
            "env",
            &[("DB_PASSWORD", original), ("OTHER", "before")],
        )),
    )
    .unwrap();
    s.edit("".into(), Some(secret_set("vault", ""))).unwrap();
    s.secret("vault", "API_TOKEN", secrets::Operation::Add)
        .unwrap();
    assert!(s.plain_value("vault", "API_TOKEN").is_err());
    assert!(s.plain_value("dev", "DB_PASSWORD").is_err());

    let draft = |id: &str, key: &str| -> Set {
        serde_json::from_value(serde_json::json!({"id":id,"name":"renamed","kind":"environment",
          "variables":[{"source":"keepPlain","key":key},{"source":"plain","key":"OTHER","value":""}]
        })).unwrap()
    };
    for (id, key) in [
        ("env", "A"),
        ("env", "UNKNOWN"),
        ("env", "OTHER"),
        ("vault", "API_TOKEN"),
    ] {
        assert!(s.edit(id.into(), Some(draft(id, key))).is_err());
    }
    assert!(s
        .edit("".into(), Some(draft("new", "DB_PASSWORD")))
        .is_err());
    assert!(Config::parse(r#"{"version":1,"sets":[{"id":"bad","name":"bad","kind":"environment","variables":[{"source":"keepPlain","key":"A"}]}]}"#).is_err());
    s.edit("env".into(), Some(draft("env", "DB_PASSWORD")))
        .unwrap();
    let config = fs::read_to_string(dir.path().join("config.json")).unwrap();
    assert!(!config.contains("keepPlain"));
    drop(s);
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    assert_eq!(s.plain_value("env", "DB_PASSWORD").unwrap(), original);
    assert_eq!(s.plain_value("env", "OTHER").unwrap(), "");
    s.switch("env", true).unwrap();
    let mut renamed = draft("env", "DB_PASSWORD");
    renamed.name = "active".into();
    s.edit("env".into(), Some(renamed)).unwrap();
    s.switch("env", false).unwrap();
    assert!(s.env.values.borrow().is_empty());
    fs::write(dir.path().join("config.json"), "{}").unwrap();
    assert!(s.plain_value("env", "DB_PASSWORD").is_err());
}

#[test]
fn plain_values_do_not_leak_into_errors_or_overwrite_existing_values() {
    let (_dir, mut s) = fixture();
    let fake = "Bearer simulated-only-42";
    s.edit("".into(), Some(set("new", &[("DB_PASSWORD", fake)])))
        .unwrap();
    s.env.write("DB_PASSWORD", Some("original")).unwrap();
    let error = s.switch("new", true).unwrap_err();
    assert!(!error.contains(fake) && !error.contains("original"));
    assert_eq!(
        s.env.read("DB_PASSWORD").unwrap().as_deref(),
        Some("original")
    );
    s.env.write("DB_PASSWORD", None).unwrap();
    s.env.fail = Some("DB_PASSWORD".into());
    assert!(!s.switch("new", true).unwrap_err().contains(fake));
    assert!(!serde_json::to_string(&s.rows().unwrap())
        .unwrap()
        .contains(fake));
    assert!(!s.has_records());
}

#[test]
fn substituted_state_files_are_not_followed_or_overwritten() {
    use std::os::unix::fs::symlink;
    let (dir, mut s) = fixture();
    let path = dir.path().join("config.json");
    let other = dir.path().join("other");
    fs::rename(&path, &other).unwrap();
    symlink(&other, &path).unwrap();
    assert!(s.switch("dev", true).is_err());
    assert!(s.edit("dev".into(), None).is_err());
    assert!(s.env.values.borrow().is_empty());
    drop(s);
    assert!(Session::open(dir.path().into(), Fake::default()).is_err());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&other, &path).unwrap();
    assert!(Session::open(dir.path().into(), Fake::default()).is_err());
}

#[test]
fn modified_recovery_is_preserved_and_missing_config_not_recreated() {
    let (dir, mut s) = fixture();
    s.switch("dev", true).unwrap();
    let path = dir.path().join("recovery.json");
    fs::write(&path, "{}").unwrap();
    assert!(s.switch("dev", false).is_err());
    assert!(s.forget("dev").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"{}");
    assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
    drop(s);
    let config = dir.path().join("config.json");
    fs::remove_file(&config).unwrap();
    assert!(Session::open(dir.path().into(), Fake::default()).is_err());
    assert!(!config.exists());
}

#[test]
fn pending_vip_without_config_is_visible_and_never_authorizes_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("vip-192.0.2.12.pending");
    let alias = dir.path().join("mock-vip-192.0.2.12");
    crate::config::write_fixture(&marker, "").unwrap();
    fs::write(&alias, "present").unwrap();
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    assert!(!dir.path().join("config.json").exists());
    for state in ["present", "unknown"] {
        fs::write(&alias, state).unwrap();
        let v = serde_json::to_value(s.snapshot(dir.path()).unwrap()).unwrap();
        assert!(v["proxyError"].as_str().unwrap().contains("192.0.2.12"));
        assert!(s.disable_all().unwrap_err().contains("VIP"));
        assert!(marker.exists());
        assert_eq!(fs::read_to_string(&alias).unwrap(), state);
    }
    fs::remove_file(alias).unwrap();
    s.disable_all().unwrap();
    assert!(!marker.exists());
}

#[test]
fn journal_drift_is_visible_until_the_original_returns() {
    let (dir, mut s) = fixture();
    s.switch("dev", true).unwrap();
    let path = dir.path().join("recovery.json");
    let saved = fs::read(&path).unwrap();
    for drift in [Some("{}"), None, Some("invalid")] {
        if let Some(data) = drift {
            crate::config::write_fixture(&path, data).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        let row = &s.rows().unwrap()[0];
        assert_eq!(row["attention"], true);
        assert!(row["message"].as_str().unwrap().contains("복원 기록"));
        assert!(s.switch("dev", false).is_err());
        assert!(s.disable_all().is_err());
        assert_eq!(s.env.read("A").unwrap().as_deref(), Some("dev"));
        assert_eq!(fs::read_to_string(&path).ok().as_deref(), drift);
        crate::config::write_fixture(&path, &saved).unwrap();
        assert_eq!(s.rows().unwrap()[0]["attention"], false);
    }
    s.disable_all().unwrap();
    crate::config::write_fixture(&path, &saved).unwrap();
    assert!(s.disable_all().is_err());
    assert!(s.edit("dev".into(), None).is_err());
}

#[test]
fn legacy_plain_values_stay_out_of_snapshots_and_can_be_restored() {
    let (dir, s) = fixture();
    let env = s.env.clone();
    let fake = "Bearer simulated-only-42";
    let mut config = s.config.clone();
    config
        .sets
        .push(set("old", &[("HEADER", fake), ("REGION", "local")]));
    config.store(&dir.path().join("config.json")).unwrap();
    drop(s);
    let mut s = Session::open(dir.path().into(), env.clone()).unwrap();
    let snapshot = serde_json::to_string(&s.snapshot(dir.path()).unwrap()).unwrap();
    assert!(!snapshot.contains(fake));
    let rows = s.rows().unwrap();
    let vars = &rows[1]["data"]["variables"];
    assert!(vars[0].get("value").is_none());
    assert_eq!(vars[0]["redacted"], true);
    assert_eq!(s.plain_value("old", "HEADER").unwrap(), fake);
    assert!(vars[1].get("value").is_none());
    assert_eq!(rows[1]["attention"], false);
    s.edit("dev".into(), Some(set("dev", &[("NORMAL", "other")])))
        .unwrap();
    assert!(fs::read_to_string(dir.path().join("config.json"))
        .unwrap()
        .contains(fake));
    for (key, value) in [("HEADER", fake), ("REGION", "local")] {
        env.write(key, Some(value)).unwrap();
        s.journal.entry("old".into()).or_default().insert(
            key.into(),
            Record {
                session: "0".into(),
                empty: false,
                confirmed: true,
                written: value.into(),
            },
        );
    }
    s.persist().unwrap();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    assert!(!serde_json::to_string(&s.snapshot(dir.path()).unwrap())
        .unwrap()
        .contains(fake));
    s.disable_all().unwrap();
    assert!(s.env.values.borrow().is_empty());
    s.edit("old".into(), Some(set("old", &[("REGION", "local")])))
        .unwrap();
    s.switch("old", true).unwrap();
}

#[test]
fn legacy_fixture_keeps_storage_shape_without_trusting_demo_references() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.json");
    let raw = include_str!("../../tests/fixture-v1.json");
    let config = Config::parse(raw).unwrap();
    assert_eq!(
        serde_json::to_value(&config).unwrap(),
        serde_json::from_str::<serde_json::Value>(raw).unwrap()
    );
    config.store(&file).unwrap();
    assert!(Session::open(dir.path().into(), Fake::default()).is_err());
    crate::config::write_fixture(&file, raw.replace("demo-secret-01", "unregistered")).unwrap();
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    assert_eq!(s.rows().unwrap().len(), 4);
    assert!(!serde_json::to_string(&s.rows().unwrap())
        .unwrap()
        .contains("secretRef"));
    assert!(s.switch("env-secret-example", true).is_err());
    let mut qa = s.find("hosts-qa").unwrap().clone();
    qa.data = Data::Hosts {
        content: "# header\r\n::1\ta.test AUTH.DevSwitch.test. # alias".into(),
    };
    s.edit(qa.id.clone(), Some(qa)).unwrap();
    s.switch("hosts-local", true).unwrap();
    assert!(s
        .switch("hosts-qa", true)
        .unwrap_err()
        .contains("auth.devswitch.test"));
    let key = "DEVSWITCH_DEMO_MODE";
    s.env.write(key, Some("outside")).unwrap();
    assert!(s.switch("env-dev", true).is_err());
    assert_eq!(s.env.read(key).unwrap().as_deref(), Some("outside"));
    s.env.write(key, Some("")).unwrap();
    s.switch("env-dev", true).unwrap();
    s.switch("env-dev", true).unwrap();
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().into(), env).unwrap();
    let rows = s.rows().unwrap();
    assert_eq!(rows[0]["enabled"], true);
    assert_eq!(rows[2]["enabled"], true);
    s.disable_all().unwrap();
    assert_eq!(s.env.read(key).unwrap().as_deref(), Some(""));
    assert_eq!(s.env.read("DEVSWITCH_DEMO_EMPTY").unwrap(), None);
    assert!(!s.has_records());
}

#[test]
fn invalid_config_and_external_save_preserve_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.json");
    for raw in ["{", r#"{"version":2,"sets":[]}"#] {
        crate::config::write_fixture(&file, raw).unwrap();
        assert!(Session::open(dir.path().into(), Fake::default()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), raw);
    }
    let empty = r#"{"version":1,"sets":[]}"#;
    crate::config::write_fixture(&file, empty).unwrap();
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    assert!(s.rows().unwrap().is_empty());
    s.edit("".into(), Some(set("one", &[("A", "1")]))).unwrap();
    crate::config::write_fixture(&file, empty).unwrap();
    assert!(s.edit("one".into(), None).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), empty);
    assert_eq!(s.rows().unwrap().len(), 1);
}

#[test]
fn validation_rejects_bad_aliases_duplicate_keys_and_invalid_vips() {
    let (_dir, mut s) = fixture();
    for line in [
        "# BEGIN DEVSWITCH",
        "127.0.0.1 1.2.3.4",
        "::1 *.test",
        "::1 a:80",
        "::1 https://a",
        "bad ip",
        "::1 a A.",
    ] {
        let host = Set {
            restore_on_quit: false,
            id: "local".into(),
            name: "local".into(),
            data: Data::Hosts {
                content: format!("# header\n{line}"),
            },
        };
        assert!(s.edit("".into(), Some(host)).unwrap_err().contains("2행"));
    }
    for (key, value) in [
        ("1bad", ""),
        ("bad-key", ""),
        ("A", "\0"),
        ("B", "duplicate"),
    ] {
        assert!(s
            .edit("".into(), Some(set("qa", &[("B", "ok"), (key, value)])))
            .is_err());
    }
    for (vip, port) in [
        ("224.0.0.1", 1234),
        ("0.0.0.0", 1234),
        ("bad vip", 1234),
        ("192.0.2.2", 0),
        ("::ffff:192.0.2.1", 1234),
    ] {
        let rule = Set {
            restore_on_quit: false,
            id: "proxy".into(),
            name: "proxy".into(),
            data: Data::Proxy {
                all_programs: true,
                program: String::new(),
                vip: vip.into(),
                port,
                target: "192.0.2.1:1234".parse().unwrap(),
            },
        };
        assert!(s.edit("".into(), Some(rule)).is_err());
    }
    assert_eq!(s.rows().unwrap().len(), 1);
}

#[test]
fn legacy_chain_validation_and_non_ipv4_drafts_survive_unrelated_saves() {
    let (dir, mut s) = legacy_fixture();
    for (id, vip) in [
        ("chain", "192.0.2.2"),
        ("domain", "db.example.test"),
        ("mapped", "::ffff:192.0.2.3"),
    ] {
        s.config.sets.push(Set {
            restore_on_quit: false,
            id: id.into(),
            name: id.into(),
            data: Data::Proxy {
                program: String::new(),
                all_programs: true,
                vip: vip.into(),
                port: 3306,
                target: "192.0.2.1:1300".parse().unwrap(),
            },
        });
    }
    s.config.store(&dir.path().join("config.json")).unwrap();
    let mut bad = s.config.clone();
    bad.profiles.push(crate::config::Profile {
        id: "bad".into(),
        name: "bad".into(),
        set_ids: vec!["vip".into(), "chain".into()],
        color: None,
    });
    assert!(bad.store(&dir.path().join("config.json")).is_err());
    let original = s.config.sets.clone();
    s.edit("".into(), Some(set("other", &[("X", "test")])))
        .unwrap();
    drop(s);
    let mut s = Session::open(dir.path().into(), Fake::default()).unwrap();
    assert!(s.config.sets.starts_with(&original));
    for id in ["domain", "mapped", "vip", "chain"] {
        assert!(s.switch(id, true).is_err());
    }
    assert!(!s.has_records());
}

#[test]
fn duplicate_keeps_redacted_values_without_sharing_session_records() {
    let (dir, mut s) = fixture();
    let original = set("dev", &[("A", "  local \r\n"), ("B", "")]);
    s.edit("dev".into(), Some(original.clone())).unwrap();
    s.switch("dev", true).unwrap();
    let before = fs::read(dir.path().join("recovery.json")).unwrap();
    let copy: Set = serde_json::from_value(serde_json::json!({
        "id":"qa","name":"QA","kind":"environment","variables":[
            {"source":"keepPlain","key":"A"},{"source":"keepPlain","key":"B"},
            {"source":"plain","key":"ADDED","value":"옮긴 값"}
        ]
    }))
    .unwrap();
    assert!(s.duplicate("missing", copy.clone()).is_err());
    s.duplicate("dev", copy.clone()).unwrap();
    assert!(s.duplicate("dev", copy).is_err());
    assert_eq!(fs::read(dir.path().join("recovery.json")).unwrap(), before);
    let env = s.env.clone();
    drop(s);
    let mut s = Session::open(dir.path().to_owned(), env).unwrap();
    let rows = s.rows().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["enabled"], true);
    assert_eq!(rows[1]["enabled"], false);
    assert_eq!(rows[1]["id"], "qa");
    assert!(!serde_json::to_string(&rows).unwrap().contains("옮긴 값"));
    for key in ["A", "B"] {
        assert_eq!(
            s.plain_value("qa", key).unwrap(),
            original.plain_value(key).unwrap()
        );
    }
    s.edit("qa".into(), Some(set("qa", &[("A", "other")])))
        .unwrap();
    s.edit("qa".into(), None).unwrap();
    assert!(s.find("dev").unwrap() == &original);
    s.switch("dev", false).unwrap();
    assert!(s.env.values.borrow().is_empty());
}

#[test]
fn duplicate_mixed_set_never_inherits_a_keychain_reference() {
    let (_dir, mut s) = fixture();
    s.edit("".into(), Some(secret_set("legacy", ""))).unwrap();
    s.secret("legacy", "API_TOKEN", secrets::Operation::Add)
        .unwrap();
    let mut injected = s.find("legacy").unwrap().clone();
    injected.id = "injected".into();
    assert!(s.duplicate("legacy", injected).is_err());
    let mut draft = secret_set("copy", "");
    if let Data::Environment { variables } = &mut draft.data {
        variables[0] = Variable::KeepPlain {
            key: "REGION".into(),
        };
    }
    assert!(s.duplicate("dev", draft.clone()).is_err());
    s.duplicate("legacy", draft).unwrap();
    let rows = s.rows().unwrap();
    let secret = &rows[2]["data"]["variables"][1];
    assert_eq!(secret["state"], "empty");
    assert!(secret["account"].is_null());
    assert_eq!(s.plain_value("copy", "REGION").unwrap(), "local");
    assert!(s.plain_value("copy", "API_TOKEN").is_err());
    assert_eq!(s.vault.items.len(), 1);
    assert!(s
        .secret("copy", "API_TOKEN", secrets::Operation::Add)
        .is_err());
    let mut draft = secret_set("copy", "");
    let Data::Environment { variables } = &mut draft.data else {
        panic!()
    };
    let Variable::Keychain(secret) = &mut variables[1] else {
        panic!()
    };
    secret.key = "COPY_TOKEN".into();
    s.edit("copy".into(), Some(draft)).unwrap();
    s.secret("copy", "COPY_TOKEN", secrets::Operation::Add)
        .unwrap();
    assert_eq!(s.vault.items.len(), 2);
    assert!(s
        .vault
        .items
        .contains_key(&("COPY_TOKEN".into(), "DevSwitch".into())));
    s.secret("copy", "COPY_TOKEN", secrets::Operation::Remove)
        .unwrap();
    s.edit("copy".into(), None).unwrap();
    assert_eq!(s.rows().unwrap()[1], rows[1]);
}

#[test]
fn duplicate_preserves_hosts_blocks_proxy_and_rejects_stale_writes() {
    let (dir, mut s) = fixture();
    for (source, data) in [
        (
            "hosts",
            Data::Hosts {
                content: "# local\r\n127.0.0.1  api.test\r\n".into(),
            },
        ),
        (
            "proxy",
            Data::Proxy {
                all_programs: false,
                program: "app.test".into(),
                vip: "db.test".into(),
                port: 3306,
                target: "[2001:db8::10]:13306".parse().unwrap(),
            },
        ),
    ] {
        let original = Set {
            restore_on_quit: false,
            id: source.into(),
            name: source.into(),
            data,
        };
        if source == "proxy" {
            assert!(s.edit("".into(), Some(original)).is_err());
            continue;
        }
        s.edit("".into(), Some(original.clone())).unwrap();
        let mut draft = original.clone();
        draft.id.push_str("-copy");
        s.duplicate(source, draft.clone()).unwrap();
        assert!(s.find(&draft.id).unwrap().data == original.data);
    }
    assert!(!s.has_records());
    let before = s.config.clone();
    let file = dir.path().join("config.json");
    let different = br#"{"version":1,"sets":[]}"#;
    fs::write(&file, different).unwrap();
    assert!(s.duplicate("dev", set("fail", &[("A", "")])).is_err());
    assert!(s.config == before);
    assert_eq!(fs::read(file).unwrap(), different);
}

#[test]
fn invalid_marker_survives_repeated_off_and_never_forces_external_cleanup() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let (d, mut s) = legacy_fixture();
    let path = d.path().join("vip-192.0.2.1.pending");
    let other = d.path().join("unrelated");
    crate::config::write_fixture(&other, []).unwrap();
    for mode in [0, 1, 2] {
        match mode {
            0 => {
                crate::config::write_fixture(&path, []).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
            }
            1 => symlink(&other, &path).unwrap(),
            _ => fs::hard_link(&other, &path).unwrap(),
        }
        s.switch("dev", true).unwrap();
        for _ in 0..2 {
            assert!(s.disable_all().is_err());
            assert!(s.env.values.borrow().is_empty());
            assert!(s.check_vips(false).is_err());
            assert_eq!(s.rows().unwrap()[1]["attention"], true);
            assert!(path.exists() && other.exists());
        }
        fs::remove_file(&path).unwrap();
    }
}
#[test]
fn audit_pending_vip_is_not_a_clean_shutdown() {
    let (d, mut s) = fixture();
    let marker = d.path().join("vip-192.0.2.12.pending");
    let external = d.path().join("mock-vip-192.0.2.12");
    crate::config::write_fixture(&marker, "").unwrap();
    fs::write(&external, "present").unwrap();
    assert!(s.snapshot(d.path()).unwrap().proxy_error.is_some());
    assert!(s.disable_all().is_err());
    let outcome = s.check_vips(false);
    assert!(marker.exists() && external.exists());
    assert!(
        outcome.is_err(),
        "quit currently accepts unverified VIP cleanup: {outcome:?}"
    );
}
#[test]
fn audit_mixed_round_trip_100_cycles_with_restart_and_manual_lines() {
    use std::io::Write;
    let (dir, mut s) = fixture();
    let path = dir.path().join("mock-hosts");
    for (id, content) in [
        ("x", "127.0.0.1 a.example.test"),
        ("y", "192.0.2.33 b.example.test"),
    ] {
        s.edit(
            "".into(),
            Some(Set {
                restore_on_quit: false,
                id: id.into(),
                name: id.into(),
                data: Data::Hosts {
                    content: content.into(),
                },
            }),
        )
        .unwrap();
    }
    for i in 0..100 {
        let mut bytes = if i % 2 == 0 {
            b"127.0.0.1 localhost".to_vec()
        } else {
            b"# old\r\n127.0.0.1 localhost\r\n".to_vec()
        };
        fs::write(&path, &bytes).unwrap();
        s.env
            .write("A", if i % 2 == 0 { Some("") } else { None })
            .unwrap();
        s.env
            .write("B", if i % 2 == 0 { None } else { Some("") })
            .unwrap();
        let env_before = s.env.values.borrow().clone();
        for id in ["dev", "x", "y"] {
            s.activate(id).unwrap();
        }
        if i % 4 == 1 {
            let manual = b"127.0.0.1 manual.test\n";
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(manual)
                .unwrap();
            bytes.extend_from_slice(manual);
        }
        if i % 5 == 0 {
            let env = s.env.clone();
            drop(s);
            s = Session::open(dir.path().into(), env).unwrap();
        }
        s.switch("x", false).unwrap();
        let remaining = fs::read_to_string(&path).unwrap();
        assert!(remaining.contains("b.example.test") && !remaining.contains("a.example.test"));
        s.disable_all().unwrap();
        s.disable_all().unwrap();
        assert_eq!(bytes, fs::read(&path).unwrap());
        assert_eq!(env_before, *s.env.values.borrow());
        assert!(!s.has_records());
        assert_eq!(s.snapshot(dir.path()).unwrap().counts(), (0, 0));
    }
}
mod keychain;
