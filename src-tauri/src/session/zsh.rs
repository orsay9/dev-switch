// 신규 대화형 셸만 동기화한다. 셸 코드는 고정하고 데이터는 NUL로 구분한다.
use super::{Environment, Journal, Record, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::Path,
};

mod install;
#[cfg(any(test, not(feature = "smoke")))]
pub(crate) use install::detached;
#[cfg(test)]
pub(super) use install::test_block;
pub use install::{configure, status, LinkState};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    session: String,
    keys: BTreeMap<String, Previous>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Previous {
    empty: bool,
    fingerprints: BTreeSet<[u8; 32]>,
}

fn fingerprint(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}

fn load<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match crate::config::read_state(path) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|_| "zsh 기록 형식 오류".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(_) => Err("zsh 기록 읽기 실패".into()),
    }
}

// Terminal은 여러 번 전환한 후에도 처음 받은 값을 새 셸에 넘길 수 있다.
pub(super) fn remember(dir: &Path, key: &str, record: &Record) -> Result<()> {
    if !dir.join("zsh-bridge").is_file() {
        return Ok(());
    }
    let path = dir.join("zsh-history.json");
    let mut history: History = load(&path)?;
    if history.session != record.session {
        history = History {
            session: record.session.clone(),
            ..Default::default()
        };
    }
    let previous = history.keys.entry(key.into()).or_default();
    previous.empty = record.empty;
    previous.fingerprints.insert(fingerprint(&record.written));
    save_history(dir, &history)
}

pub(super) fn forget(dir: &Path, keys: impl Iterator<Item = String>) -> Result<()> {
    if !dir.join("zsh-bridge").is_file() {
        return Ok(());
    }
    let mut history: History = load(&dir.join("zsh-history.json"))?;
    for key in keys {
        history.keys.remove(&key);
    }
    save_history(dir, &history)
}

fn save_history(dir: &Path, history: &History) -> Result<()> {
    let save = || -> io::Result<()> {
        let temp = tempfile::NamedTempFile::new_in(dir)?;
        let bytes = serde_json::to_vec(history)?;
        temp.as_file().write_all(&bytes)?;
        temp.as_file().sync_all()?;
        if !install::stage_history(dir, &bytes).map_err(io::Error::other)? {
            return Ok(());
        }
        temp.persist(dir.join("zsh-history.json"))?;
        Ok(())
    };
    save().map_err(|_| "zsh 복원 기록을 저장하지 못했습니다.".into())
}

fn changes(
    env: &impl Environment,
    dir: &Path,
    inherited: impl Fn(&str) -> Option<String>,
) -> Result<Vec<u8>> {
    let journal: Journal = load(&dir.join("recovery.json"))?;
    let mut history: History = load(&dir.join("zsh-history.json"))?;
    let mut active = BTreeMap::new();
    for (key, record) in journal.into_values().flatten() {
        if active.insert(key, record).is_some() {
            return Err("중복된 복원 기록".into());
        }
    }
    if active.is_empty() && history.keys.is_empty() {
        return Ok(Vec::new());
    }
    let session = env.session()?;
    if history.session != session {
        history.keys.clear();
    }
    let keys: BTreeSet<_> = active.keys().chain(history.keys.keys()).collect();
    let mut output = Vec::new();
    for key in keys {
        if !valid_key(key) || super::check_variable_name(key).is_err() {
            continue;
        }
        let current = inherited(key);
        let previous = history.keys.get(key);
        let stale = current.as_deref().is_some_and(|value| {
            previous.is_some_and(|p| p.fingerprints.contains(&fingerprint(value)))
        });
        let target = if let Some(record) = active.get(key) {
            if record.session != session || !record.confirmed || record.written.contains('\0') {
                continue;
            }
            if current.is_some() && !stale && !(record.empty && current.as_deref() == Some("")) {
                continue;
            }
            Some(record.written.as_str())
        } else if stale {
            previous.filter(|p| p.empty).map(|_| "")
        } else {
            continue;
        };
        // launchctl과 기록이 다르면 외부 변경으로 간주하고 셸을 건드리지 않는다.
        if current.as_deref() == target || env.read(key)?.as_deref() != target {
            continue;
        }
        let action = if target.is_some() { "set" } else { "unset" };
        for part in [action, key.as_str(), target.unwrap_or_default()] {
            output.extend_from_slice(part.as_bytes());
            output.push(0);
        }
    }
    Ok(output)
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit())
}

pub fn run(env: &impl Environment) {
    use std::io::IsTerminal;
    if io::stdout().is_terminal() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    if let Ok(data) = changes(env, dir, |k| {
        std::env::var_os(k).map(|v| v.to_string_lossy().into_owned())
    }) {
        let _ = io::stdout().write_all(&data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    struct Mock(&'static str, Option<&'static str>);
    impl Environment for Mock {
        fn session(&self) -> Result<String> {
            Ok(self.0.into())
        }
        fn read(&self, _: &str) -> Result<Option<String>> {
            Ok(self.1.map(str::to_owned))
        }
        fn write(&self, _: &str, _: Option<&str>) -> Result<()> {
            panic!("read only")
        }
    }

    #[test]
    fn previous_values_only_in_same_session() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        fs::write(dir.join("zsh-bridge"), []).unwrap();
        let mut r = Record {
            session: "login".into(),
            empty: false,
            confirmed: true,
            written: "first".into(),
        };
        remember(dir, "EXAMPLE", &r).unwrap();
        r.written = "second".into();
        remember(dir, "EXAMPLE", &r).unwrap();
        let old = |_: &str| Some("first".to_string());
        let off = Mock("login", None);
        assert_eq!(changes(&off, dir, old).unwrap(), b"unset\0EXAMPLE\0\0");
        assert!(changes(&Mock("other", None), dir, old).unwrap().is_empty());
        assert!(changes(&off, dir, |_| Some("outside".into()))
            .unwrap()
            .is_empty());
        assert!(changes(&Mock("login", Some("external")), dir, old)
            .unwrap()
            .is_empty());
        r.empty = true;
        remember(dir, "EXAMPLE", &r).unwrap();
        assert_eq!(
            changes(&Mock("login", Some("")), dir, old).unwrap(),
            b"set\0EXAMPLE\0\0"
        );
        let on = Mock("login", Some("second"));
        let mut journal = Journal::new();
        journal
            .entry("a".into())
            .or_default()
            .insert("EXAMPLE".into(), r);
        crate::config::write_fixture(
            dir.join("recovery.json"),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
        assert_eq!(changes(&on, dir, old).unwrap(), b"set\0EXAMPLE\0second\0");
        assert!(changes(&on, dir, |_| Some("outside".into()))
            .unwrap()
            .is_empty());
        assert!(changes(&off, dir, old).unwrap().is_empty());
    }

    #[test]
    fn confirmed_plain_values_reach_new_tabs_but_execution_controls_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let fake = "Bearer simulated-only-42";
        let record =
            serde_json::json!({"confirmed":true,"session":"login","empty":false,"written":fake});
        let journal =
            serde_json::json!({"set":{"API_TOKEN":record,"PATH":record,"DYLD_TEST":record}});
        crate::config::write_fixture(dir.path().join("recovery.json"), journal.to_string())
            .unwrap();
        assert_eq!(
            changes(&Mock("login", Some(fake)), dir.path(), |_| None).unwrap(),
            b"set\0API_TOKEN\0Bearer simulated-only-42\0"
        );
        assert!(
            changes(&Mock("login", Some("outside")), dir.path(), |_| None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn actual_zsh_reads_literals_before_user_settings() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let dir = home.join("Library/Application Support/io.github.orsay9.devswitch/session");
        fs::create_dir_all(&dir).unwrap();
        let bridge = dir.join("zsh-bridge");
        fs::write(&bridge, b"#!/bin/sh\n/bin/cat \"$HOME/records\"\n").unwrap();
        fs::set_permissions(&bridge, fs::Permissions::from_mode(0o700)).unwrap();
        let value = "  'test' \"$1\" \n$(touch DANGER) `touch DANGER`  ";
        let data=format!("set\0DEVSWITCH_STR\0{value}\0set\0DEVSWITCH_EMPTY\0\0unset\0DEVSWITCH_OLD\0\0set\0DEVSWITCH_USER\0app\0");
        fs::write(home.join("records"), data).unwrap();
        fs::write(
            home.join(".zshrc"),
            format!(
                "{}export DEVSWITCH_USER=mine\n",
                test_block(&fs::read(&bridge).unwrap())
            ),
        )
        .unwrap();
        for flag in ["-ic", "-lic"] {
            let out=Command::new("/bin/zsh").env_clear().env("HOME",home).env("ZDOTDIR",home).env("DEVSWITCH_OLD","old").env("EXPECTED",value).current_dir(home)
                .args([flag,r#"[[ "$DEVSWITCH_STR" == "$EXPECTED" && -v DEVSWITCH_EMPTY && -z "$DEVSWITCH_EMPTY" && ! -v DEVSWITCH_OLD && "$DEVSWITCH_USER" == mine ]] && /bin/sh -c 'test "$DEVSWITCH_STR" = "$EXPECTED"'"#]).output().unwrap();
            assert!(out.status.success(), "zsh {flag}: {:?}", out.status);
            assert!(!home.join("DANGER").exists());
        }
        fs::write(&bridge, b"#!/bin/sh\n/usr/bin/touch DANGER\n").unwrap();
        for missing in [false, true] {
            if missing {
                fs::remove_file(&bridge).unwrap();
            }
            let out = Command::new("/bin/zsh")
                .env_clear()
                .env("HOME", home)
                .env("ZDOTDIR", home)
                .current_dir(home)
                .args(["-ic", "[[ $DEVSWITCH_USER == mine ]]"])
                .output()
                .unwrap();
            assert!(out.status.success());
            assert!(!home.join("DANGER").exists());
        }
    }
}
