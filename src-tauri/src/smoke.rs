// 별도 빌드에서만 실행한다. 실제 앱 데이터 대신 임시 폴더를 쓴다.
use std::{
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};

// UI 테스트는 Mac 세션 화면에서도 실제 launchctl을 링크하지 않는다.
#[derive(Default)]
pub struct Memory(std::cell::RefCell<std::collections::BTreeMap<String, String>>);
impl crate::environment::Environment for Memory {
    fn session(&self) -> crate::config::Result<String> {
        Ok("smoke".into())
    }
    fn read(&self, key: &str) -> crate::config::Result<Option<String>> {
        Ok(self.0.borrow().get(key).cloned())
    }
    fn write(&self, key: &str, value: Option<&str>) -> crate::config::Result<()> {
        if let Some(v) = value {
            self.0.borrow_mut().insert(key.into(), v.into());
        } else {
            self.0.borrow_mut().remove(key);
        }
        Ok(())
    }
}

pub fn run_twice() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir
        .path()
        .join("Library/Application Support/io.github.orsay9.devswitch");
    let legacy = data.join("demo");
    for phase in ["first", "restart"] {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .env("DEVSWITCH_SMOKE_DIR", dir.path())
            .env("DEVSWITCH_SMOKE_PHASE", phase)
            .status()
            .unwrap();
        assert!(status.success(), "smoke: {phase}");
        if phase == "first" {
            assert!(!data.join("session/vip-192.0.2.1.pending").exists());
            // 구버전 앱이 저장했을 설정으로 재시작한다. IPC 생성 경로는 열지 않는다.
            let file = data.join("session/config.json");
            let mut config = crate::config::Config::read(&file).unwrap();
            config.sets.insert(
                2,
                crate::config::Set {
                    restore_on_quit: false,
                    id: "vip".into(),
                    name: "VIP".into(),
                    data: crate::config::Data::Proxy {
                        vip: "192.0.2.1".into(),
                        all_programs: true,
                        program: String::new(),
                        port: 3306,
                        target: "127.0.0.1:13306".parse().unwrap(),
                    },
                },
            );
            config.profiles.push(crate::config::Profile {
                id: "mixed".into(),
                name: "Mixed".into(),
                set_ids: vec![config.sets[1].id.clone(), "vip".into()],
                color: None,
            });
            let vault = config.sets.iter_mut().find(|s| s.name == "Vault").unwrap();
            vault.data=serde_json::from_value(serde_json::json!({"kind":"environment","variables":[
                {"key":"test","source":"keychain","secretRef":"a883d19a-713a-4bb3-93e3-b1d16edf3758"}
            ]})).unwrap();
            config.store(&file).unwrap();
            assert!(!legacy.exists());
            std::fs::create_dir(&legacy).unwrap();
            std::fs::write(legacy.join("config.json"), b"invalid legacy data").unwrap();
        } else {
            assert_eq!(
                std::fs::read(legacy.join("config.json")).unwrap(),
                b"invalid legacy data"
            );
            assert!(!legacy.join("use-session").exists());
            assert_eq!(
                std::fs::read(data.join("session/mock-hosts")).unwrap(),
                b"127.0.0.1 localhost"
            );
            println!("PASS: selected Hosts restored on menu quit after cancelled authorization");
        }
    }
}

pub fn prepare(app: &tauri::App) -> std::io::Result<PathBuf> {
    let home = PathBuf::from(std::env::var_os("DEVSWITCH_SMOKE_DIR").unwrap()).canonicalize()?;
    assert!(home.starts_with(std::env::temp_dir().canonicalize()?));
    let dir = home.join("Library/Application Support/io.github.orsay9.devswitch");
    let path = dir.join("session");
    let handle = app.handle().clone();
    thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            thread::sleep(Duration::from_secs(1));
            let panel = handle.get_webview_window("switcher").unwrap();
            let editor = handle.get_webview_window("manager").unwrap();
            wait(&editor, "!!document.querySelector('.dashboard') && !document.querySelector('#mode, fieldset')");
            assert!(editor.is_visible().unwrap() && !panel.is_visible().unwrap());
            if std::env::var("DEVSWITCH_SMOKE_PHASE").unwrap() == "first" {
                check_tray(&editor, "모두 꺼짐");
                check_hosts_warning(&dir, &editor, &panel);
            }
            check_dock(&editor, true);
            editor.close().unwrap();
            check_dock(&editor, false);
            // AppKit reports Accessory before the close animation hands off focus.
            wait(&editor, "!document.hasFocus()");
            thread::sleep(Duration::from_millis(300));
            assert!(!editor.is_visible().unwrap());
            println!("PASS: launch dashboard, close to menu bar with Dock hidden");
            tray_click(&panel, true);
            tray_click(&panel, false);
            tray_click(&panel, true);
            click(&panel, "#manage");
            wait(
                &editor,
                "document.hasFocus() && !document.querySelector('#zsh').hidden",
            );
            check_dock(&editor, true);
            assert!(!panel.is_visible().unwrap() && panel_presented(&panel, false));
            if std::env::var("DEVSWITCH_SMOKE_PHASE").unwrap() == "restart" {
                wait(&editor,"Array.from(document.querySelectorAll('.open-set .name'),n=>n.textContent).join('|')==='Local API|Session|VIP|Vault|Copy' && document.querySelector('#count').textContent==='1개 켜짐'");
                check_search(&editor);
                for window in [&editor, &panel] {
                    wait(window, "!document.querySelector('.profile-apply[aria-current=true]') && Array.from(document.querySelectorAll('.profile-line .name'),n=>n.textContent).join('|')==='QA|Local|Mixed' && document.querySelector('.profile-line .profile-dot').style.backgroundColor==='rgb(255, 255, 255)'");
                }
                for window in [&editor, &panel] {
                    wait(window,"document.querySelector('.profile-line:last-child .profile-apply')?.disabled && !document.querySelector('.toggle[aria-label=VIP]')");
                    window.eval(r#"window.blocked=0;for(const request of [{action:'switch',id:'vip',target:true},{action:'applyprofile',id:'mixed',target:true}])window.__TAURI_INTERNALS__.invoke('change',{request}).catch(e=>{if(String(e).includes('Proxy'))window.blocked++})"#).unwrap();
                    wait(window,"window.blocked===2 && document.querySelector('#count').textContent==='1개 켜짐'");
                }
                assert!(!dir.join("session/vip-192.0.2.1.pending").exists());
                click(&editor, ".profile-line:last-child .profile-edit");
                click(&editor, ".members input[value=vip]");
                click(&editor, ".profile-editor .primary");
                wait(&editor,"!document.querySelector('dialog') && !document.querySelector('.profile-line:last-child .profile-apply').disabled");
                click(&editor, "nav .keychain .pick");
                wait(&editor,"!!document.querySelector('.migrate') && document.querySelector('.secret details input:last-of-type').value.length===64");
                click(&editor, ".migrate");
                wait(&editor, "document.querySelector('dialog input')?.value==='devuser' && document.querySelector('dialog').textContent.includes('app.devswitch.demo.secret.v1')");
                click(&editor, "dialog button");
                wait(
                    &editor,
                    "!!document.querySelector('.migrate') && !document.querySelector('.retire')",
                );
                click(&editor, ".migrate");
                eval(
                    &editor,
                    "document.querySelector('dialog input').value='migrated-user';true",
                );
                click(&editor, "dialog .danger");
                wait(&editor,"!!document.querySelector('.retire') && document.querySelectorAll('.secret > details').length===2 && document.querySelector('.secret details input:last-of-type').value==='migrated-user' && document.querySelector('.secret details input[aria-label=Service]').value==='test'");
                let flag = home.join("mock-vault");
                for (scenario, label) in [
                    ("legacy-missing", "항목 없음"),
                    ("legacy-unknown", "확인 불가"),
                ] {
                    std::fs::write(&flag, scenario).unwrap();
                    tauri::Emitter::emit(&handle, "changed", ()).unwrap();
                    wait(&editor, &format!("document.querySelector('.secret').innerText.includes('기존 형식 · {label}') && !document.querySelector('.unregister') && !!document.querySelector('.replace')"));
                }
                std::fs::remove_file(flag).unwrap();
                tauri::Emitter::emit(&handle, "changed", ()).unwrap();
                wait(&editor, "!!document.querySelector('.unregister') && !!document.querySelector('.retire')");
                println!(
                    "PASS: rollback blocked for missing or unverifiable previous Keychain item"
                );
                click(&editor, ".retire");
                click(&editor, "dialog .danger");
                wait(&editor,"!document.querySelector('.retire') && document.querySelectorAll('.secret > details').length===1 && !!document.querySelector('.replace')");
                println!("PASS: legacy Keychain opt-in, cancel, coexistence and separate removal");
                click(&editor, "nav .proxy .pick");
                wait(&editor,"document.querySelector('fieldset').disabled && !document.querySelector('.duplicate,.primary,.title .toggle')");
                click(&editor, "#home");
                click(&editor, ".set-line:last-child .open-set");
                wait(
                    &editor,
                    "document.querySelectorAll('.pair textarea.masked').length===4",
                );
                click(&editor, ".pair:nth-child(3) .plain-visibility");
                wait(
                    &editor,
                    "document.querySelector('.pair:nth-child(3) textarea').value==='  가😀=x#y  '",
                );
                click(&editor, ".pair .plain-visibility");
                wait(
                    &editor,
                    "document.querySelector('.pair textarea').value==='changed placeholder'",
                );
                println!("PASS: restart retained copied and imported values");
                wait(&panel, "document.querySelector('.toggle[aria-label=\"Local API\"]')?.getAttribute('aria-checked')==='true' && !document.querySelector('.toggle[aria-label=VIP]')");
                click(&panel, "#off");
                wait(
                    &panel,
                    "document.querySelector('#count').textContent==='0개 켜짐'",
                );
                assert_eq!(
                    std::fs::read(dir.join("session/mock-hosts")).unwrap(),
                    b"127.0.0.1 localhost"
                );
                println!("PASS: legacy Proxy read-only, mixed profile rejected in both windows, Hosts preserved until disable all");
                println!("PASS: restart retained session order and ignored legacy demo data");
                check_quit_restore(&dir.join("session"), &editor, &panel);
            }
            wait(
                &editor,
                "!!document.querySelector('.dashboard .empty') && !document.querySelector('.pick')",
            );
            let file = dir.join("session/mock-hosts");
            click(&editor, ".cleanup summary");
            wait(&editor, "document.querySelector('.cleanup[open] code')?.textContent==='~/Library/Application Support/io.github.orsay9.devswitch/'");
            click(&editor, ".cleanup summary");
            click(&editor, "#zsh");
            click(&editor, "dialog .danger");
            wait(
                &editor,
                "document.querySelector('#zsh').textContent.includes('해제')",
            );
            let rc = home.join(".zshrc");
            assert!(std::fs::read_to_string(&rc)
                .unwrap()
                .contains("DevSwitch zsh v2"));
            std::fs::write(&rc, include_bytes!("session/startup-v1.zsh")).unwrap();
            tauri::Emitter::emit(&handle, "changed", ()).unwrap();
            wait(&editor, "!document.querySelector('#upgrade-zsh').hidden");
            click(&editor, "#upgrade-zsh");
            click(&editor, "dialog .danger");
            wait(&editor, "document.querySelector('#upgrade-zsh').hidden");
            assert!(std::fs::read_to_string(&rc)
                .unwrap()
                .contains("DevSwitch zsh v2"));
            click(&editor, "#zsh");
            click(&editor, "dialog .danger");
            wait(
                &editor,
                "!document.querySelector('#zsh').textContent.includes('해제')",
            );
            assert!(!home.join(".zshrc").exists());
            println!("PASS: zsh opt-in and removal (temporary home)");
            click(&editor, ".create");
            eval(
                &editor,
                "document.querySelector('.title input').value='Session';true",
            );
            eval(&editor, "document.querySelector('.title input').dispatchEvent(new Event('input',{bubbles:true}));true");
            click(&editor, "#home");
            click(&editor, "dialog button");
            wait(
                &editor,
                "document.querySelector('.title input')?.value==='Session'",
            );
            check_new_variables(&editor);
            click(&editor, ".primary");
            wait(&editor,"document.querySelectorAll('.pick').length===1 && document.querySelectorAll('.title .toggle').length===1");
            check_plain_editor(&editor, &panel);
            tray_click(&panel, true);
            wait(&panel, "document.querySelectorAll('.toggle').length===1");
            click(&panel, ".toggle");
            wait(&editor, "document.querySelector('.pair input').disabled && document.querySelector('.pair button:last-child').disabled && document.querySelector('fieldset > button').disabled");
            click(&editor, ".plain-visibility");
            wait(&editor, "document.querySelector('.pair textarea').readOnly && document.querySelector('.pair textarea').value==='changed placeholder'");
            click(&editor, ".plain-visibility");
            check_masked(&editor);
            check_tray(&editor, "1개 켜짐");
            let recovery = dir.join("session/recovery.json");
            let original = std::fs::read(&recovery).unwrap();
            std::fs::write(&recovery, "{}").unwrap();
            tauri::Emitter::emit(&handle, "changed", ()).unwrap();
            wait(&editor,"document.querySelector('.testing .warning')?.textContent.includes('recovery.json')");
            wait(
                &panel,
                "document.querySelector('.summary.environment .state')?.textContent==='확인 필요'",
            );
            click(&panel, "#off");
            wait(
                &panel,
                "document.querySelector('output').textContent.includes('변경 실패')",
            );
            check_tray(&panel, "확인 필요 1건 · 0개 켜짐");
            assert_eq!(std::fs::read(&recovery).unwrap(), b"{}");
            std::fs::write(&recovery, original).unwrap();
            tauri::Emitter::emit(&handle, "changed", ()).unwrap();
            wait(
                &panel,
                "document.querySelector('.toggle')?.getAttribute('aria-checked')==='true'",
            );
            click(&panel, "#off");
            wait(&editor, "!document.querySelector('.pair input').disabled");
            check_masked(&editor);
            click(&editor, ".plain-visibility");
            wait(
                &editor,
                "!document.querySelector('.pair textarea').readOnly",
            );
            check_tray(&editor, "모두 꺼짐");
            println!("PASS: Mac session, save, toggle, restore (memory)");
            click(&editor, "#add");
            eval(&editor,"document.querySelector('.title input').value='Local API';document.querySelector('select').value='hosts';document.querySelector('select').dispatchEvent(new Event('change'));document.querySelector('textarea').value='127.0.0.1 smoke.test';true");
            click(&editor, ".primary");
            wait(&editor, "document.querySelectorAll('.pick').length===2");
            check_immediate_toggle(&editor, ".title .toggle", ".actions");
            wait(&editor, "document.querySelector('fieldset').disabled");
            wait(
                &editor,
                "document.querySelector('.actions').getBoundingClientRect().top===window.actionTop",
            );
            assert!(std::fs::read_to_string(&file)
                .unwrap()
                .contains("smoke.test"));
            let record = dir.join("session/hosts-state.json");
            let saved = dir.join("session/hosts-state.saved");
            std::fs::rename(&record, &saved).unwrap();
            tauri::Emitter::emit(&handle, "changed", ()).unwrap();
            wait(&editor, "document.querySelector('.testing .warning')?.textContent.includes('소유 기록') && document.querySelector('fieldset').disabled && document.querySelector('.actions .danger').disabled && !document.querySelector('.title input').disabled");
            wait(
                &panel,
                "document.querySelector('.summary.hosts .state')?.textContent==='확인 필요'",
            );
            std::fs::rename(&saved, &record).unwrap();
            tauri::Emitter::emit(&handle, "changed", ()).unwrap();
            wait(&editor, "!!document.querySelector('.title .toggle')");
            check_unrelated_hosts_edit(&file, &editor, &panel);
            let keep = dir.join("session/mock-keep-backup");
            let backup = dir.join("session/.devswitch-backup/previous");
            std::fs::write(&keep, "").unwrap();
            click(&panel, "#off");
            wait(&editor, "document.querySelector('.testing .warning')?.textContent.includes('권한과 백업') && document.querySelector('fieldset').disabled");
            wait(
                &panel,
                "document.querySelector('.summary.hosts .state')?.textContent==='확인 필요'",
            );
            assert_eq!(std::fs::read(&file).unwrap(), b"127.0.0.1 localhost");
            assert!(std::fs::read_to_string(&backup)
                .unwrap()
                .contains("smoke.test"));
            std::fs::remove_file(keep).unwrap();
            std::fs::remove_file(backup).unwrap();
            click(&panel, "#off");
            wait(&editor, "!document.querySelector('fieldset').disabled");
            wait(&panel, "document.querySelector('.toggle[aria-label=\"Local API\"]')?.getAttribute('aria-checked')==='false'");
            assert_eq!(std::fs::read(&file).unwrap(), b"127.0.0.1 localhost");
            println!("PASS: both windows retain the last Hosts OFF warning until backup recovery and verification");
            click(&editor, "#add");
            eval(&editor, "const kind = document.querySelector('.title select'); kind.value='keychain'; kind.dispatchEvent(new Event('change')); true");
            wait(&editor, "document.querySelector('.secret .account')?.value==='devuser' && !document.querySelector('.secret .account').readOnly");
            eval(&editor,"document.querySelector('.title input').value='Vault';document.querySelector('.secret input').value='API_TOKEN';document.querySelector('.secret .account').value='custom-user';true");
            click(&editor, ".primary");
            wait(&editor, "!!document.querySelector('.register')");
            click(&editor, ".register");
            wait(&editor, "!!document.querySelector('.replace') && !document.querySelector('.testing button') && document.querySelector('.secret details input[aria-label=Service]').value==='API_TOKEN' && document.querySelector('.secret details input[aria-label=Account]').value==='custom-user' && document.querySelector('.secret .account').readOnly && Array.from(document.querySelectorAll('.secret details input')).every(input=>input.readOnly)");
            check_tray(&editor, "모두 꺼짐");
            click(&editor, ".secret > details > summary");
            click(&editor, ".access-guide summary");
            wait(
                &editor,
                "document.querySelector('.access-guide').innerText.includes('API_TOKEN')",
            );
            click(&editor, ".open-keychain");
            wait(
                &editor,
                "document.querySelector('output').innerText.includes('API_TOKEN')",
            );
            check_keychain_auth(&home, &editor, &panel);
            click(&editor, ".replace");
            wait(
                &editor,
                "document.querySelector('output').innerText.includes('저장했습니다')",
            );
            wait(&panel, "document.querySelectorAll('.toggle').length===2 && document.querySelector('.summary.keychain .name')?.textContent==='Vault' && document.querySelector('.summary.keychain .state').textContent==='등록됨' && !document.body.innerText.includes('API_TOKEN') && !document.querySelector('.summary button')");
            check_keychain_draft(&home, &editor, &panel);
            click(&editor, ".duplicate");
            wait(&editor, "document.querySelector('.secret input').value==='API_TOKEN' && document.querySelector('.secret .account').value==='devuser' && !document.querySelector('.secret .account').readOnly && !document.querySelector('.secret details,.register,.replace,.unregister,.title .toggle')");
            click(&editor, ".cancel-copy");
            click(&editor, ".unregister");
            wait(
                    &editor,
                    "document.querySelector('.secret').innerText.includes('미등록') && document.querySelector('.secret .account').value==='devuser' && !document.querySelector('.open-keychain')",
                );
            println!("PASS: Keychain login default, custom account, read-only lookup, replace, no switch and unregister (memory)");
            wait(
                &panel,
                "document.querySelector('.summary.keychain .state')?.textContent==='미등록'",
            );
            click(&editor, "#add");
            wait(
                &editor,
                "!document.querySelector('option[value=tcp],option[value=proxy]')",
            );
            check_authorization_wait(&dir.join("session"), &editor, &panel);

            eval(
                &panel,
                "document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));true",
            );
            wait(&editor, "!document.querySelector('fieldset').disabled");
            click(&editor, "#home");
            click(&editor, ".dashboard .toggle");
            wait(
                &panel,
                "document.querySelector('#count').textContent==='1개 켜짐'",
            );
            click(&editor, ".stats .active");
            wait(&editor, "document.querySelectorAll('.set-line').length===1");
            click(&editor, ".open-set");
            wait(&editor, "document.querySelector('.pair input')?.disabled && !document.querySelector('.plain-visibility').disabled");
            click(&editor, ".plain-visibility");
            wait(
                &editor,
                "document.querySelector('.pair textarea')?.readOnly && document.querySelector('.pair textarea').value==='changed placeholder'",
            );
            click(&editor, "#home");
            assert!(!panel.is_visible().unwrap() && panel_presented(&panel, false));
            click(&editor, ".reorder");
            drag_first_to_second(&editor, ".set-line");
            wait(&editor,"document.querySelector('.pick .name')?.textContent==='Local API' && !document.querySelector('main').inert");
            wait(&panel,"document.querySelector('nav .name')?.textContent==='Local API' && document.querySelectorAll('.toggle')[1].getAttribute('aria-checked')==='true'");

            click(&editor, ".set-line:last-child .move");
            wait(
                &panel,
                "document.querySelectorAll('nav .name')[1]?.textContent==='Vault'",
            );
            click(&editor, ".set-line:nth-child(2) .move:last-child");
            wait(
                &panel,
                "document.querySelectorAll('nav .name')[2]?.textContent==='Vault'",
            );
            click(&editor, ".reorder");
            click(&editor, ".list-tools button:last-child");
            click(&editor, "dialog .danger");
            wait(
                &panel,
                "document.querySelector('#count').textContent==='0개 켜짐'",
            );
            println!("PASS: dashboard filters, ordering, edits, disable all and Escape");
            check_copy_import(&editor, &panel);
            check_profiles(&dir.join("session"), &editor, &panel);

            tray_click(&panel, true);
            click(&panel, ".toggle[aria-label=\"Local API\"]");
            wait(
                &panel,
                "document.querySelector('#count').textContent==='1개 켜짐'",
            );
            assert!(!dir.join("session/vip-192.0.2.1.pending").exists());
            panel
                .eval("document.querySelector('#quit').click()")
                .unwrap();
            thread::sleep(Duration::from_secs(10));
            panic!("menu quit timed out");
        }));
        handle.exit(if result.is_ok() { 0 } else { 1 });
    });
    Ok(path)
}

fn check_hosts_warning(dir: &std::path::Path, editor: &WebviewWindow, panel: &WebviewWindow) {
    let file = dir.join("session/mock-hosts");
    let clean = std::fs::read(&file).unwrap();
    let marker = dir.join("session/vip-192.0.2.12.pending");
    let alias = dir.join("session/mock-vip-192.0.2.12");
    std::fs::write(&alias, "unknown").unwrap();
    crate::config::write_fixture(&marker, "").unwrap();
    tauri::Emitter::emit(editor.app_handle(), "changed", ()).unwrap();
    for window in [editor, panel] {
        wait(window,"document.querySelector('#proxy-error:not([hidden])')?.textContent.includes('192.0.2.12')");
    }
    click(panel, "#off");
    wait(
        panel,
        "document.querySelector('output').textContent.includes('변경 실패')",
    );
    check_tray(panel, "확인 필요 1건 · 0개 켜짐");
    assert!(marker.exists());
    // 포커스 이동 없이 종료 실패 직후 두 창 모두 실제 개수를 다시 조회해야 한다.
    for window in [editor, panel] {
        window
            .eval("document.querySelector('#count').textContent='stale'")
            .unwrap();
        wait(
            window,
            "document.querySelector('#count').textContent==='stale'",
        );
    }
    click(panel, "#quit");
    wait(
        panel,
        "document.querySelector('dialog .danger')?.textContent.includes('경고 확인')",
    );
    for window in [editor, panel] {
        wait(
            window,
            "document.querySelector('#count').textContent==='0개 켜짐'",
        );
    }
    check_tray(panel, "확인 필요 1건 · 0개 켜짐");
    click(panel, "dialog button");
    crate::request_quit(editor.app_handle().clone());
    wait(
        editor,
        "document.querySelector('dialog .danger')?.textContent.includes('경고 확인')",
    );
    click(editor, "dialog button");
    assert!(marker.exists());
    std::fs::remove_file(alias).unwrap();
    click(panel, "#off");
    for window in [editor, panel] {
        wait(window, "document.querySelector('#proxy-error').hidden");
    }
    check_tray(panel, "모두 꺼짐");
    assert!(!marker.exists());
    println!(
        "PASS: unresolved VIP without a set, failed query and verified recovery in both windows"
    );
    let orphan = b"# BEGIN DEVSWITCH\n::1 orphan.test\n# END DEVSWITCH\n";
    std::fs::write(&file, orphan).unwrap();
    tauri::Emitter::emit(editor.app_handle(), "changed", ()).unwrap();
    for window in [editor, panel] {
        wait(window, "document.querySelector('#hosts-error:not([hidden])')?.textContent.includes('소유 기록') && !document.querySelector('.block')");
    }
    wait(editor, "document.querySelector('.stats .all strong').textContent==='0' && document.querySelector('.stats .issues strong').textContent==='1'");
    check_tray(editor, "확인 필요 1건 · 0개 켜짐");
    click(editor, ".stats .issues");
    wait(editor, "document.querySelector('.set-list').innerText.includes('소유 기록') && !document.querySelector('.set-list .empty')");
    click(panel, "#off");
    wait(panel, "document.querySelector('output').textContent.includes('변경 실패') && !document.querySelector('#hosts-error').hidden");
    assert_eq!(std::fs::read(&file).unwrap(), orphan);
    std::fs::write(&file, clean).unwrap();
    tauri::Emitter::emit(editor.app_handle(), "changed", ()).unwrap();
    for window in [editor, panel] {
        wait(window, "document.querySelector('#hosts-error').hidden");
    }
    wait(editor, "document.querySelector('.stats .issues strong').textContent==='0' && !!document.querySelector('.set-list .empty')");
    click(editor, ".stats .all");
    check_tray(editor, "모두 꺼짐");
    println!("PASS: both windows warn about an unowned Hosts block without sets");
}

fn check_unrelated_hosts_edit(
    file: &std::path::Path,
    editor: &WebviewWindow,
    panel: &WebviewWindow,
) {
    click(editor, "#add");
    eval(editor, "document.querySelector('.title input').value='Other';document.querySelector('select').value='hosts';document.querySelector('select').dispatchEvent(new Event('change'));document.querySelector('textarea').value='::1 other.test';true");
    click(editor, ".primary");
    wait(editor, "document.querySelectorAll('.pick').length===3");

    let original = std::fs::read_to_string(file).unwrap();
    let conflict = format!("{original}::1 smoke.test\n");
    std::fs::write(file, &conflict).unwrap();
    tauri::Emitter::emit(editor.app_handle(), "changed", ()).unwrap();
    for window in [editor, panel] {
        wait(window, "document.querySelector('.summary.hosts .name')?.textContent==='Local API' && document.querySelectorAll('.summary.hosts').length===1");
    }
    wait(editor, "!document.querySelector('fieldset').disabled && !document.querySelector('.actions .danger').disabled");
    click(editor, ".actions .danger");
    click(editor, "dialog .danger");
    wait(editor, "document.querySelectorAll('.pick').length===2 && document.querySelector('.issues strong')?.textContent==='1'");
    assert_eq!(std::fs::read_to_string(file).unwrap(), conflict);
    std::fs::write(file, original).unwrap();
    tauri::Emitter::emit(editor.app_handle(), "changed", ()).unwrap();
    wait(
        editor,
        "document.querySelector('.issues strong').textContent==='0'",
    );
    click(editor, ".block:last-child .pick");
    wait(
        editor,
        "document.querySelector('fieldset')?.disabled && !!document.querySelector('textarea')",
    );
    println!("PASS: a manual Hosts conflict leaves an unrelated set editable");
}

fn check_dock(window: &WebviewWindow, visible: bool) {
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::MainThreadMarker;
    let start = Instant::now();
    loop {
        let (tx, rx) = mpsc::channel();
        window
            .run_on_main_thread(move || {
                let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
                tx.send(app.activationPolicy() == NSApplicationActivationPolicy::Regular)
                    .unwrap();
            })
            .unwrap();
        if rx.recv_timeout(Duration::from_secs(3)).unwrap() == visible {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "Dock visible expected {visible}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn eval(window: &WebviewWindow, js: &str) -> String {
    let (tx, rx) = mpsc::channel();
    window
        .eval_with_callback(js, move |v| {
            let _ = tx.send(v);
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(5)).unwrap_or_default()
}
fn wait(window: &WebviewWindow, js: &str) {
    let start = Instant::now();
    loop {
        if eval(window, js) == "true" {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "timeout: {js}");
        thread::sleep(Duration::from_millis(100));
    }
}
fn drag_first_to_second(editor: &WebviewWindow, selector: &str) {
    let script = r#"(() => {
        const list = document.querySelectorAll('ROW');
        if (!list[0].draggable || !list[1].draggable) return false;
        const dataTransfer = new DataTransfer();
        for (const [index, type] of [[0,'dragstart'],[1,'dragover'],[1,'drop']])
            list[index].dispatchEvent(new DragEvent(type,{dataTransfer,bubbles:true,cancelable:true}));
        return true;
    })()"#;
    assert_eq!(eval(editor, &script.replace("ROW", selector)), "true");
}

fn click(window: &WebviewWindow, selector: &str) {
    // 두 창의 갱신 순서는 정해져 있지 않다. 대상 행이 렌더링된 뒤 한 번만 클릭한다.
    wait(
        window,
        &format!("!document.querySelector('main').inert && !!document.querySelector('{selector}')"),
    );
    assert_eq!(
        eval(
            window,
            &format!("document.querySelector('{selector}').click();true")
        ),
        "true",
        "click: {selector}"
    );
}

// 다른 Space에 있는 창도 Tauri에서는 visible, focused가 모두 true일 수 있다.
fn panel_presented(panel: &WebviewWindow, open: bool) -> bool {
    use objc2_app_kit::{NSWindow, NSWindowOcclusionState};

    let (tx, rx) = mpsc::channel();
    let handle = panel.clone();
    panel
        .run_on_main_thread(move || {
            // SAFETY: 메인 스레드에서 현재 전환 창의 NSWindow를 잠시 조회한다.
            let window = unsafe { &*handle.ns_window().unwrap().cast::<NSWindow>() };
            let ready = if open {
                window.isOnActiveSpace()
                    && window
                        .occlusionState()
                        .contains(NSWindowOcclusionState::Visible)
                    && window
                        .parentWindow()
                        .is_some_and(|p| p.isVisible() && p.ignoresMouseEvents())
            } else {
                window.parentWindow().is_none()
            };
            let _ = tx.send(ready);
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(3)).unwrap()
}

// WebView의 표시와 별개로 실제 NSStatusBarButton에 적용된 상태를 확인한다.
fn check_tray(window: &WebviewWindow, expected: &str) {
    let tray = window.app_handle().tray_by_id("devswitch").unwrap();
    let start = Instant::now();
    let expected = format!("DevSwitch · {expected}");
    loop {
        let tooltip = tray
            .with_inner_tray_icon(|inner| {
                let mtm = objc2_foundation::MainThreadMarker::new().unwrap();
                inner
                    .ns_status_item()?
                    .button(mtm)?
                    .toolTip()
                    .map(|t| t.to_string())
            })
            .unwrap();
        if tooltip.as_ref() == Some(&expected) {
            assert!(tray.icon_is_template().unwrap());
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "tray did not reach {expected}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

// 합성 이벤트는 앱 자신의 상태 막대 창으로만 전달한다. 전역 마우스는 이동하지 않는다.
fn tray_click(panel: &WebviewWindow, open: bool) {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::{MainThreadMarker, NSPoint};
    let tray = panel.app_handle().tray_by_id("devswitch").unwrap();
    // 포커스가 바뀌면 다른 모니터의 상태 항목이 반환될 수 있다. 클릭 시점을 기준으로 한다.
    let rect = tray.rect().unwrap().unwrap();
    tray.with_inner_tray_icon(|inner| {
        let mtm = MainThreadMarker::new().unwrap();
        let item = inner.ns_status_item().unwrap();
        let button = item.button(mtm).unwrap();
        let window = button.window().unwrap();
        let size = button.bounds().size;
        let point = NSPoint::new(size.width/2., size.height/2.);
        for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, point, NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 1, 1, 1.
            ).unwrap();
            window.sendEvent(&event);
        }
    }).unwrap();
    let start = Instant::now();
    while panel.is_visible().unwrap() != open
        || (open && !panel.is_focused().unwrap())
        || !panel_presented(panel, open)
    {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "tray click: expected open={open}, visible={}, focused={}, presentation ready={}",
            panel.is_visible().unwrap(),
            panel.is_focused().unwrap(),
            panel_presented(panel, open)
        );
        thread::sleep(Duration::from_millis(50));
    }
    if open {
        let scale = panel.scale_factor().unwrap();
        let pos = rect.position.to_physical::<i32>(scale);
        let size = rect.size.to_physical::<i32>(scale);
        let origin = panel.outer_position().unwrap();
        let width = panel.outer_size().unwrap().width as i32;
        assert!((origin.x..origin.x + width).contains(&(pos.x + size.width / 2)));
        assert!(
            (origin.y - pos.y - size.height).abs() <= (8. * scale) as i32,
            "icon {rect:?}, panel {origin:?}"
        );
    }
    println!(
        "PASS: tray click open={open}, panel {:?}",
        panel.outer_position().unwrap()
    );
}

pub fn mock_authorization(dir: &std::path::Path) -> crate::config::Result<()> {
    let hold = dir.join("hold-auth");
    if !hold.is_file() {
        return Ok(());
    }
    std::fs::write(dir.join("auth-started"), "").unwrap();
    let start = Instant::now();
    while hold.is_file() && start.elapsed() < Duration::from_secs(6) {
        thread::sleep(Duration::from_millis(20));
    }
    Err("인증 취소".into())
}

fn check_immediate_toggle(window: &WebviewWindow, selector: &str, buttons: &str) {
    wait(window, "!document.querySelector('main').inert");
    let js = r#"(()=>{
        const control=document.querySelector('CONTROL');
        const bar=document.querySelector('BUTTONS');
        window.actionTop=bar.getBoundingClientRect().top;
        control.click();
        return control.getAttribute('aria-checked')==='true'
            && !document.querySelector('output').textContent
            && bar.getBoundingClientRect().top===window.actionTop
            && (matchMedia('(prefers-reduced-motion: reduce)').matches ||
                control.querySelector('span').getAnimations().length>0);
    })()"#
        .replace("CONTROL", selector)
        .replace("BUTTONS", buttons);
    assert_eq!(eval(window, &js), "true", "immediate switch feedback");
}

fn check_authorization_wait(dir: &std::path::Path, editor: &WebviewWindow, panel: &WebviewWindow) {
    let before = std::fs::read(dir.join("mock-hosts")).unwrap();
    let hold = dir.join("hold-auth");
    std::fs::write(&hold, "").unwrap();
    check_immediate_toggle(panel, ".toggle[aria-label=\"Local API\"]", "footer");
    let start = Instant::now();
    while !dir.join("auth-started").is_file() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "mock authorization not reached"
        );
        thread::sleep(Duration::from_millis(20));
    }
    let start = Instant::now();
    for window in [editor, panel] {
        window.eval(r#"window.authProbes = 0; for(let i=0;i<16;i++) window.__TAURI_INTERNALS__.invoke("snapshot").catch(e=>{if(e==="SESSION_BUSY")window.authProbes++})"#).unwrap();
    }
    editor.eval(r#"window.queued = false; window.__TAURI_INTERNALS__.invoke("change",{request:{action:"zsh",target:false}}).then(()=>window.queued=true)"#).unwrap();
    for window in [editor, panel] {
        wait(window, "window.authProbes===16");
    }
    let probes = start.elapsed();
    assert_eq!(eval(editor, "window.queued"), "false");
    panel.eval(r#"window.__TAURI_INTERNALS__.invoke("quit").catch(e=>window.quitBusy=String(e).includes("진행 중"))"#).unwrap();
    wait(panel, "window.quitBusy===true");
    check_tray(panel, "모두 꺼짐");
    assert!(start.elapsed() < Duration::from_secs(4));
    std::fs::remove_file(hold).unwrap();
    wait(editor, "window.queued===true");
    wait(panel, "!document.querySelector('main').inert && document.querySelector('output').textContent.includes('변경 실패')");
    wait(panel, "document.querySelector('.toggle[aria-label=\"Local API\"]').getAttribute('aria-checked')==='false' && document.querySelector('footer').getBoundingClientRect().top===window.actionTop");
    println!("PASS: immediate animated switches, error rollback and stable action bars");
    assert_eq!(std::fs::read(dir.join("mock-hosts")).unwrap(), before);
    println!("PASS: mock auth, 32 snapshot replies in two windows {probes:?}, busy quit, cancellation and queued change");
}

fn check_keychain_auth(dir: &std::path::Path, editor: &WebviewWindow, panel: &WebviewWindow) {
    let hold = dir.join("hold-auth");
    let started = dir.join("auth-started");
    let path =
        dir.join("Library/Application Support/io.github.orsay9.devswitch/session/config.json");
    let before = std::fs::read(&path).unwrap();
    wait(
        editor,
        "document.querySelector('.set-help').textContent.includes('본인 인증')",
    );
    for selector in [".replace", ".unregister"] {
        std::fs::write(&hold, "").unwrap();
        click(editor, selector);
        let start = Instant::now();
        while !started.is_file() {
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(20));
        }
        editor
            .eval(
                r#"window.duplicateBlocked=false;
            window.__TAURI_INTERNALS__.invoke("secret",{id:"probe",key:"API_TOKEN",op:"remove"})
                .catch(e=>window.duplicateBlocked=String(e).includes("진행 중"))"#,
            )
            .unwrap();
        panel.eval(r#"window.snapshotBusy=false;
            window.__TAURI_INTERNALS__.invoke("snapshot").catch(e=>window.snapshotBusy=e==="SESSION_BUSY")"#).unwrap();
        wait(
            editor,
            "window.duplicateBlocked && document.querySelector('main').inert",
        );
        wait(panel, "window.snapshotBusy && document.querySelector('.summary.keychain .state').textContent==='등록됨'");
        assert!(start.elapsed() < Duration::from_secs(4));
        std::fs::remove_file(&hold).unwrap();
        wait(editor, "!document.querySelector('main').inert && document.querySelector('output').textContent.includes('취소') && !!document.querySelector('.replace')");
        assert!(std::fs::read(&path).unwrap() == before);
        std::fs::remove_file(&started).unwrap();
    }
    println!(
        "PASS: Keychain auth wait, duplicate rejection, responsive windows and cancelled edits"
    );
}

fn check_keychain_draft(dir: &std::path::Path, editor: &WebviewWindow, panel: &WebviewWindow) {
    let flag = dir.join("mock-vault");
    let notify = || tauri::Emitter::emit(editor.app_handle(), "changed", ()).unwrap();
    click(editor, ".add-secret");
    eval(
        editor,
        "document.querySelector('.secret:last-child input').value='OLD_KEY';true",
    );
    click(editor, ".primary");
    wait(editor,"document.querySelector('.secret:last-child .register')!==null && !document.querySelector('main').inert");
    click(editor, ".secret:last-child > button:last-child");
    click(editor, ".add-secret");
    eval(
        editor,
        r#"document.querySelector('.title input').value='Editing'; document.querySelector('.secret:last-child input').value='NEW_KEY';document.querySelector('.secret:last-child .account').value='second-user';document.querySelector('.title input').dispatchEvent(new Event('input',{bubbles:true}));true"#,
    );
    let draft="document.querySelector('.title input').value==='Editing' && document.querySelectorAll('.secret').length===2 && document.querySelector('.secret:last-child input').value==='NEW_KEY' && document.querySelector('.secret:last-child .account').value==='second-user'";
    std::fs::write(&flag, "missing").unwrap();
    notify();
    wait(editor,"document.querySelector('.secret').innerText.includes('항목 없음') && !!document.querySelector('.secret .register') && !document.querySelector('.secret details')");
    assert_eq!(eval(editor, draft), "true", "lost draft on missing");
    check_tray(editor, "확인 필요 1건 · 0개 켜짐");
    click(editor, ".secret .register");
    wait(
        editor,
        "document.querySelector('output').innerText.includes('먼저 저장')",
    );
    std::fs::write(&flag, "unknown").unwrap();
    notify();
    wait(editor,"document.querySelector('.secret').innerText.includes('확인 불가') && !document.querySelector('.secret:first-child button, .secret details')");
    assert_eq!(eval(editor, draft), "true");
    editor.close().unwrap();
    check_dock(editor, false);
    wait(editor, "!document.hasFocus()");
    std::fs::remove_file(flag).unwrap();
    click(panel, "#manage");
    wait(editor,"document.hasFocus() && !!document.querySelector('.secret .replace') && document.querySelector('.secret details input[aria-label=Service]').value==='API_TOKEN' && document.querySelector('.secret details input[aria-label=Account]').value==='custom-user' && document.querySelector('.secret .account').readOnly");
    assert_eq!(eval(editor, draft), "true");
    click(editor, "#home");
    wait(editor, "!!document.querySelector('dialog[open]')");
    click(editor, "dialog button");
    assert_eq!(eval(editor, draft), "true");
    click(editor, ".primary");
    wait(
        panel,
        "document.querySelector('.summary.keychain .name').textContent==='Editing'",
    );
    wait(editor,"document.querySelector('.secret:last-child input').value==='NEW_KEY' && document.querySelector('.secret:last-child .account').value==='second-user' && !!document.querySelector('.secret:last-child .register')");
    click(editor, ".secret:last-child > button:last-child");
    eval(
        editor,
        "document.querySelector('.title input').value='Vault';true",
    );
    click(editor, ".primary");
    wait(
        panel,
        "document.querySelector('.summary.keychain .name').textContent==='Vault'",
    );
    eval(editor,"document.querySelector('.title input').value='Discard';document.querySelector('.title input').dispatchEvent(new Event('input',{bubbles:true}));true");
    click(editor, "#home");
    click(editor, "dialog .danger");
    wait(editor, "!!document.querySelector('.dashboard')");
    click(editor, "nav .keychain .pick");
    wait(editor,"document.querySelector('.title input')?.value==='Vault' && !!document.querySelector('.unregister')");
    println!("PASS: live Keychain updates, draft name and rows, reopen, save and discard");
}

fn check_copy_import(editor: &WebviewWindow, panel: &WebviewWindow) {
    wait(editor, "document.querySelector('#count').textContent==='0개 켜짐' && document.querySelector('.set-line:nth-child(2) .toggle')?.getAttribute('aria-checked')==='false'");
    click(editor, ".set-line:nth-child(2) .open-set");
    wait(
        editor,
        "document.querySelector('.title input').value==='Session'",
    );
    eval(editor, "document.querySelector('.title input').value='Draft';document.querySelector('.title input').dispatchEvent(new Event('input',{bubbles:true}));true");
    click(editor, ".duplicate");
    click(editor, "dialog button");
    wait(editor, "document.querySelector('.title input').value==='Draft' && !document.querySelector('dialog')");
    click(editor, ".duplicate");
    click(editor, "dialog .danger");
    click(editor, ".cancel-copy");
    wait(editor, "document.querySelector('.title input').value==='Session' && !document.querySelector('dialog')");
    click(editor, ".title .toggle");
    wait(editor, "document.querySelector('.import-env').disabled && document.querySelector('.title .toggle')?.getAttribute('aria-checked')==='true' && document.querySelector('#count').textContent==='1개 켜짐'");
    click(editor, ".duplicate");
    wait(editor, "!document.querySelector('.import-env').disabled && !document.querySelector('.title .toggle,.actions .danger')");
    eval(
        editor,
        "document.querySelector('.title input').value='Copy';true",
    );
    let paste = || {
        click(editor, ".import-env");
        eval(
            editor,
            r##"document.querySelector('.dotenv textarea').value="# comment\nEXTRA='  가😀=x#y  '\nEMPTY=";true"##,
        );
        click(editor, ".dotenv .primary");
        wait(editor, "document.querySelectorAll('.dotenv li').length===2 && !document.querySelector('.dotenv textarea') && !document.querySelector('.dotenv').innerText.includes('가😀')");
    };
    paste();
    click(editor, ".dotenv button");
    wait(editor, "!document.querySelector('dialog') && document.querySelectorAll('.pair').length===2 && document.querySelector('.title input').value==='Copy'");
    paste();
    click(editor, ".dotenv .primary");
    wait(editor, "document.querySelectorAll('.pair textarea.masked').length===4 && !document.querySelector('dialog')");
    wait(editor, "document.querySelectorAll('.pick').length===3");
    click(editor, ".import-env");
    eval(
        editor,
        r#"document.querySelector('.dotenv textarea').value='NEW=ok\nEXTRA=simulated-value';true"#,
    );
    click(editor, ".dotenv .primary");
    wait(editor, "document.querySelector('.dotenv .warning').innerText.includes('2행') && !document.querySelector('.dotenv .warning').innerText.includes('simulated-value')");
    click(editor, ".dotenv button");
    wait(editor, "!document.querySelector('dialog')");
    click(editor, "article .primary");
    wait(editor, "!document.querySelector('main').inert");
    wait(editor, "document.querySelectorAll('.pick').length===4 && document.querySelector('.selected .name')?.textContent==='Copy' && document.querySelector('#count').textContent==='1개 켜짐'");
    tray_click(panel, true);
    wait(panel, "document.querySelector('.toggle[aria-label=Copy]')?.getAttribute('aria-checked')==='false' && document.querySelector('.toggle[aria-label=Session]').getAttribute('aria-checked')==='true'");
    click(panel, ".toggle[aria-label=Copy]");
    wait(panel, "document.querySelector('.replacement li')?.textContent==='Session' && document.querySelector('.replacement strong')?.textContent==='Copy'");
    click(panel, "dialog button");
    wait(panel,"!document.querySelector('dialog') && document.querySelector('.toggle[aria-label=Session]').getAttribute('aria-checked')==='true'");
    click(panel, ".toggle[aria-label=Copy]");
    click(panel, ".replacement .primary");
    wait(editor, "document.querySelector('.title .toggle')?.getAttribute('aria-checked')==='true' && document.querySelector('#count').textContent==='1개 켜짐'");
    click(panel, "#manage");
    wait(editor, "document.hasFocus()");
    click(editor, "#home");
    click(editor, ".toggle[aria-label=Session]");
    wait(editor, "document.querySelector('.replacement li')?.textContent==='Copy' && document.querySelector('.replacement strong')?.textContent==='Session'");
    click(editor, ".replacement .primary");
    wait(panel, "document.querySelector('.toggle[aria-label=Copy]')?.getAttribute('aria-checked')==='false' && document.querySelector('.toggle[aria-label=Session]').getAttribute('aria-checked')==='true'");
    check_tray(editor, "1개 켜짐");
    tray_click(panel, true);
    println!("PASS: cancel and confirm conflicting sets in the panel, switch back in dashboard");
    click(panel, "#off");
    wait(
        panel,
        "document.querySelector('#count').textContent==='0개 켜짐'",
    );
    click(panel, "#manage");
    wait(editor, "document.hasFocus()");
    click(editor, "#home");
    println!("PASS: active set copy, dirty draft, masked .env preview, cancel, duplicate key and separate save");
}

fn check_interrupted(path: &std::path::Path, editor: &WebviewWindow, panel: &WebviewWindow) {
    let config = crate::config::Config::read(&path.join("config.json")).unwrap();
    let id = |name: &str| &config.sets.iter().find(|s| s.name == name).unwrap().id;
    let log = path.join("switch-pending.json");
    let record = serde_json::json!({"token":"smoke","on":id("Copy"),"off":[id("Session")]});
    crate::config::write_fixture(&log, record.to_string()).unwrap();
    for window in [editor, panel] {
        eval(window, "window.dispatchEvent(new Event('focus'));true");
        wait(
            window,
            "document.querySelectorAll('nav .state.warning').length===2",
        );
    }
    for window in [editor, panel] {
        wait(window,"document.querySelectorAll('.profile-line.attention small.warning').length===2 && document.querySelector('.profile-line small').textContent.includes('확인 필요') && document.querySelector('.profile-line .profile-dot').style.backgroundColor==='rgb(255, 255, 255)'");
    }
    check_tray(editor, "확인 필요 2건 · 0개 켜짐");
    click(editor, "nav .block:last-child .pick");
    wait(
        editor,
        "document.querySelector('.testing .warning')?.textContent.includes('전환 중단')",
    );
    click(editor, ".testing button");
    click(editor, "dialog .danger");
    wait(panel,"!document.querySelector('nav .state.warning') && document.querySelectorAll('.toggle').length===3");
    check_tray(editor, "모두 꺼짐");
    assert!(!log.exists());
    click(editor, "#home");
    println!("PASS: interrupted switch warning in both windows and acknowledgment");
}

fn check_new_variables(editor: &WebviewWindow) {
    click(editor, ".primary");
    wait(editor, "document.querySelector('output').textContent.includes('항목을 하나 이상') && !document.querySelector('.pick')");
    eval(editor, "document.querySelector('.pair input').value='DB_PASSWORD';document.querySelector('.pair textarea').value='Bearer simulated-only\\nexample';true");
    click(editor, ".plain-visibility");
    check_masked(editor);
    click(editor, "fieldset > button");
    wait(
        editor,
        "document.activeElement===document.querySelector('.pair:last-child input')",
    );
    eval(
        editor,
        "document.querySelector('.pair:last-child textarea').value=' ';true",
    );
    click(editor, ".primary");
    wait(
        editor,
        "document.querySelector('output').textContent.includes('변수 이름')",
    );
    eval(
        editor,
        "document.querySelector('.pair:last-child textarea').value='';true",
    );
    click(editor, "fieldset > button");
    eval(
        editor,
        "document.querySelector('.pair:last-child input').value='ALLOW_EMPTY';true",
    );
    click(editor, "fieldset > button");
}

fn check_masked(editor: &WebviewWindow) {
    wait(
        editor,
        r#"(() => {
        const field=document.querySelector('.pair textarea.masked');
        const button=field?.nextElementSibling;
        return !!field && field.offsetWidth>0 && field.readOnly && field.value==='' && field.defaultValue===''
          && button.getAttribute('aria-pressed')==='false' && !!button.querySelector('svg')
          && button.nextElementSibling.getAttribute('aria-label')==='변수 삭제';
    })()"#,
    );
}

fn check_plain_editor(editor: &WebviewWindow, panel: &WebviewWindow) {
    check_masked(editor);
    wait(editor, "document.querySelectorAll('.pair').length===2 && document.querySelector('.set-help').textContent.includes('평문')");
    click(editor, ".pair:last-child .plain-visibility");
    wait(editor, "document.querySelector('.pair:last-child input').value==='ALLOW_EMPTY' && document.querySelector('.pair:last-child textarea:not(.masked)')?.value===''");
    // 기존 행은 실수로 이름을 비워도 저장에서 빠지거나 삭제되지 않아야 한다.
    eval(
        editor,
        "document.querySelector('.pair:last-child input').value='';true",
    );
    click(editor, ".primary");
    wait(
        editor,
        "document.querySelector('output').textContent.includes('변수 이름')",
    );
    eval(
        editor,
        "document.querySelector('.pair:last-child input').value='ALLOW_EMPTY';true",
    );
    click(editor, "fieldset > button");
    for window in [editor, panel] {
        window
            .eval(
                r#"(function probe() { window.__TAURI_INTERNALS__.invoke("snapshot").then(({rows})=>{
            const v=rows[0].data.variables[0];
            window.noPlainValue=v.key==="DB_PASSWORD" && !("value" in v);
            window.plainId=rows[0].id;
        }).catch(e=>{if(e==="SESSION_BUSY")setTimeout(probe,100)}) })()"#,
            )
            .unwrap();
        wait(window, "window.noPlainValue===true");
    }
    panel.eval(r#"window.__TAURI_INTERNALS__.invoke("plain_value",{id:window.plainId,key:"DB_PASSWORD"}).catch(e=>window.deniedPlain=String(e).includes("설정 관리"))"#).unwrap();
    wait(panel, "window.deniedPlain===true");
    // 값 열람 없이 이름만 바꿔도 원문이 보존되어야 한다.
    eval(
        editor,
        "document.querySelector('.title input').value='Renamed';true",
    );
    click(editor, ".primary");
    wait(
        panel,
        "!!document.querySelector('.toggle[aria-label=Renamed]')",
    );
    click(editor, ".plain-visibility");
    wait(
        editor,
        r#"document.querySelector('.pair textarea')?.value==='Bearer simulated-only\nexample'"#,
    );
    eval(editor,"document.querySelector('.title input').value='Session';document.querySelector('.pair textarea').value='changed placeholder';true");
    click(editor, ".plain-visibility");
    check_masked(editor);
    click(editor, ".plain-visibility");
    wait(
        editor,
        "document.querySelector('.pair textarea').value==='changed placeholder'",
    );
    click(editor, ".plain-visibility");
    click(editor, ".primary");
    wait(
        panel,
        "!!document.querySelector('.toggle[aria-label=Session]')",
    );
    click(editor, ".plain-visibility");
    wait(
        editor,
        "document.querySelector('.pair textarea')?.value==='changed placeholder'",
    );
    click(editor, ".pair button");
    check_masked(editor);
    println!(
        "PASS: skipped blank new rows, retained empty values and masked drafts, stable eye toggle"
    );
    println!("PASS: plain choice, hidden snapshots, manager-only reveal, rename and value edit");
}

fn check_profile_group(editor: &WebviewWindow, panel: &WebviewWindow) {
    wait(
        panel,
        r#"(() => {
        const group = document.querySelector('.profile-group');
        const header = group.querySelector('summary');
        const first = group.querySelector('.profile-line');
        const gap = first.getBoundingClientRect().top - header.getBoundingClientRect().bottom;
        return group.open && group.nextElementSibling.matches('.nav-meta')
            && Math.abs(gap) <= 2
            && document.querySelector('.profile-apply[aria-current=true] .profile-action').textContent==='끄기';
    })()"#,
    );
    click(panel, ".profile-group summary");
    // WebKit은 접힌 details 내부 행의 이전 높이를 반환할 수 있어 실제 그룹과 세트 위치를 비교한다.
    wait(
        panel,
        r#"(() => {
        const group = document.querySelector('.profile-group');
        const header = group.querySelector('summary');
        return !group.open && group.querySelector('.collapsed-name')?.textContent==='QA'
            && group.clientHeight===header.offsetHeight
            && group.nextElementSibling.getBoundingClientRect().top - header.getBoundingClientRect().bottom < 10;
    })()"#,
    );
    tray_click(panel, false);
    tray_click(panel, true);
    click(panel, ".toggle[aria-label=Copy]");
    wait(panel, "!document.querySelector('.profile-group').open && document.querySelector('#count').textContent==='1개 켜짐'");
    click(panel, ".profile-group summary");
    wait(
        panel,
        "document.querySelector('.profile-line small')?.textContent==='일부 적용 · 1/2'",
    );
    click(panel, ".profile-apply");
    wait(
        panel,
        "document.querySelector('#count').textContent==='2개 켜짐'",
    );
    click(panel, ".profile-apply");
    for window in [editor, panel] {
        wait(window, "document.querySelector('#count').textContent==='0개 켜짐' && !document.querySelector('.profile-apply[aria-current=true]')");
    }
    // 직접 켠 구성 세트는 프로필을 꺼도 유지한다.
    click(panel, ".toggle[aria-label=Copy]");
    click(panel, ".profile-apply");
    wait(
        panel,
        "document.querySelector('#count').textContent==='2개 켜짐'",
    );
    click(panel, ".profile-apply");
    wait(panel,"document.querySelector('#count').textContent==='1개 켜짐' && document.querySelector('.toggle[aria-label=Copy]').getAttribute('aria-checked')==='true'");
    click(panel, "#off");
    wait(panel,"document.querySelector('#count').textContent==='0개 켜짐' && document.querySelector('output').textContent==='모두 껐습니다.'");
    wait(panel, "document.querySelector('output').textContent===''");
    println!("PASS: profile drag, group layout and collapse, partial apply, profile off in both windows, independent sets and toast timeout");
}

fn check_quit_restore(dir: &std::path::Path, editor: &WebviewWindow, panel: &WebviewWindow) -> ! {
    // 패널의 '모두 끄기'와 관리 창의 상태 갱신은 서로 다른 요청이다.
    wait(editor, "document.querySelector('#count').textContent==='0개 켜짐' && !document.querySelector('main').inert");
    click(editor, "nav .keychain .pick");
    wait(editor, "!!document.querySelector('.secret') && !document.querySelector('.restore-on-quit:not([hidden])')");
    click(editor, "nav .block:first-child .pick");
    wait(editor,"document.querySelector('.title input')?.value==='Local API' && !document.querySelector('.restore-on-quit input').checked && !document.querySelector('fieldset').disabled && document.querySelector('.title .toggle')?.getAttribute('aria-checked')==='false'");
    click(editor, ".title .toggle");
    wait(editor,"document.querySelector('#count').textContent==='1개 켜짐' && document.querySelector('fieldset').disabled && !document.querySelector('.restore-on-quit input').disabled");
    click(editor, ".restore-on-quit input");
    click(editor, ".primary");
    wait(editor,"document.querySelector('output').textContent.includes('저장했습니다') && document.querySelector('.restore-on-quit input').checked");
    click(editor, ".duplicate");
    wait(editor, "!!document.querySelector('.cancel-copy') && !document.querySelector('.restore-on-quit input').checked");
    click(editor, ".cancel-copy");
    let file = dir.join("mock-hosts");
    let before = std::fs::read(&file).unwrap();
    assert_ne!(before, b"127.0.0.1 localhost");
    editor.close().unwrap();
    check_dock(editor, false);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    let hold = dir.join("hold-auth");
    let started = dir.join("auth-started");
    if started.exists() {
        std::fs::remove_file(&started).unwrap();
    }
    std::fs::write(&hold, "").unwrap();
    crate::request_quit(editor.app_handle().clone());
    let start = Instant::now();
    while !started.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "quit authorization not reached"
        );
        thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_file(hold).unwrap();
    wait(editor,"document.querySelector('output').textContent.includes('종료 보류') && document.querySelector('output').textContent.includes('인증 취소')");
    assert!(editor.is_visible().unwrap());
    assert_eq!(std::fs::read(&file).unwrap(), before);
    wait(
        editor,
        "document.querySelector('.testing')?.textContent.includes('해제 재시도')",
    );
    click(editor, "#home");
    click(editor, ".stats .issues");
    wait(editor, "Array.from(document.querySelectorAll('.set-line .name')).some(item=>item.textContent==='Local API')");
    println!("PASS: failed quit restore shows the affected set in the issues filter");
    click(panel, "#quit");
    thread::sleep(Duration::from_secs(10));
    panic!("selected quit retry timed out");
}

fn check_search(editor: &WebviewWindow) {
    let search = |query: &str, expected: &str| {
        let script = r#"(() => {
            const input = document.querySelector('.dashboard input[type=search]');
            input.focus();
            input.value = 'QUERY';
            input.dispatchEvent(new Event('input', { bubbles: true }));
            return document.activeElement === input &&
                Array.from(document.querySelectorAll('.open-set .name'), n => n.textContent).join('|') === 'EXPECTED' &&
                !document.querySelector('.reorder, .profile-reorder');
        })()"#;
        assert_eq!(
            eval(
                editor,
                &script.replace("QUERY", query).replace("EXPECTED", expected)
            ),
            "true",
            "search {query}"
        );
    };
    search("  sMoKe.Te  ", "Local API");
    search("db_pass", "Session|Copy");
    search("miXed", "Session|VIP");
    wait(editor,"document.querySelectorAll('.profile-line').length===1 && document.querySelector('.profile-apply').disabled");
    search("changed placeholder", "");
    search("test", "Local API");
    search("127.0.0.1", "");
    search("Vau", "Vault");
    click(editor, ".stats .active");
    wait(editor,"!!document.querySelector('.set-list .empty') && document.querySelector('.stats .all strong').textContent==='5'");
    search("smoke", "Local API");
    assert_eq!(eval(editor,"document.querySelector('.dashboard input').dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));true"),"true");
    wait(editor,"document.querySelector('.dashboard input').value==='' && document.querySelectorAll('.open-set').length===1");
    click(editor, ".stats .all");
    wait(
        editor,
        "!!document.querySelector('.reorder') && !!document.querySelector('.profile-reorder')",
    );
    println!("PASS: search scope, profile membership, filter, input focus and ordering");
}

fn check_profiles(dir: &std::path::Path, editor: &WebviewWindow, panel: &WebviewWindow) {
    wait(panel,"!document.querySelector('.profile-group') && document.querySelector('.nav-meta span').textContent==='세트'");
    for (name, member, color) in [("Local", 2, "000000"), ("QA", 3, "fFffFf")] {
        click(editor, ".new-profile");
        wait(editor,"document.querySelectorAll('.members input').length===3 && document.querySelectorAll('.swatches button').length===8");
        for n in 1..=8 {
            click(editor, &format!(".swatches button:nth-child({n})"));
            wait(editor,"document.querySelectorAll('.swatches button[aria-pressed=true]').length===1 && document.querySelector('[aria-label=HEX]').value.length===7");
        }
        click(editor, ".color-fields button");
        wait(
            editor,
            "document.querySelector('[aria-label=HEX]').value===''",
        );
        eval(
            editor,
            &format!("document.querySelector('.profile-name').value='{name}';true"),
        );
        click(editor, ".members label:first-child input");
        click(editor, &format!(".members label:nth-child({member}) input"));
        let fill = |channel: &str, value: &str| {
            eval(editor,&format!("(()=>{{let f=document.querySelector('[aria-label={channel}]');f.value='{value}';f.dispatchEvent(new Event('input',{{bubbles:true}}));return true;}})()"));
        };
        fill("HEX", "00");
        wait(
            editor,
            "document.querySelector('.profile-editor .primary').disabled",
        );
        fill("HEX", "00ff00");
        wait(
            editor,
            "document.querySelector('[aria-label=G]').value==='255'",
        );
        fill("R", "256");
        wait(
            editor,
            "document.querySelector('.profile-editor .primary').disabled",
        );
        fill("R", "255");
        wait(
            editor,
            "document.querySelector('[aria-label=HEX]').value==='#FFFF00'",
        );
        fill("HEX", color);
        click(editor, ".profile-editor .primary");
        wait(editor, "!document.querySelector('.profile-editor')");
    }
    wait(
        editor,
        "document.querySelectorAll('.profile-line').length===2",
    );
    click(editor, ".profile-reorder");
    wait(editor, "!document.querySelector('.profile-apply') && !!document.querySelector('.profile-line .move')");
    drag_first_to_second(editor, ".profile-line");
    for window in [panel, editor] {
        wait(window,"document.querySelector('.profile-line .name')?.textContent==='QA' && document.querySelector('.profile-line .profile-dot').style.backgroundColor==='rgb(255, 255, 255)' && document.querySelector('.profile-line:last-child .profile-dot').style.backgroundColor==='rgb(0, 0, 0)'");
    }
    click(editor, ".profile-reorder");
    for window in [editor, panel] {
        wait(window, "document.querySelector('.nav-meta span').textContent==='세트' && document.querySelector('#count').textContent==='0개 켜짐'");
    }
    click(editor, ".profile-edit");
    click(editor, ".color-fields button");
    click(editor, ".profile-editor .actions button:nth-last-child(2)");
    click(editor, "dialog:not(.profile-editor) .danger");
    wait(editor,"!document.querySelector('dialog') && document.querySelector('.profile-line .profile-dot').style.backgroundColor==='rgb(255, 255, 255)'");
    println!(
        "PASS: profile membership, order, palette, RGB and HEX, preview, cancel and both windows"
    );
    check_interrupted(dir, editor, panel);
    wait(
        editor,
        "document.querySelectorAll('.profile-line:not(.attention)').length===2",
    );
    let hold = dir.join("hold-auth");
    std::fs::write(&hold, "").unwrap();
    click(editor, ".profile-line:last-child .profile-apply");
    for window in [editor, panel] {
        wait(window,"!!document.querySelector('.profile-line:last-child [aria-busy=true]') && !document.querySelector('.profile-apply[aria-current=true]')");
    }
    panel.eval(r#"window.queued=false;window.__TAURI_INTERNALS__.invoke("change",{request:{action:"disable"}}).then(()=>window.queued=true)"#).unwrap();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(eval(panel, "window.queued"), "false");
    std::fs::remove_file(hold).unwrap();
    wait(panel, "window.queued===true");
    wait(editor,"document.querySelector('output').textContent.includes('취소') && !document.querySelector('.profile-apply[aria-current=true]') && document.querySelector('#count').textContent==='0개 켜짐'");
    assert!(!dir.join("switch-pending.json").exists());
    click(editor, ".profile-line:last-child .profile-apply");
    for window in [editor, panel] {
        wait(window,"document.querySelector('.profile-apply[aria-current=true] .name')?.textContent==='Local' && document.querySelector('#count').textContent==='2개 켜짐'");
    }
    click(editor, ".profile-apply[aria-current=true]");
    for window in [editor, panel] {
        wait(window, "document.querySelector('#count').textContent==='0개 켜짐' && !document.querySelector('.profile-apply[aria-current=true]')");
    }
    click(editor, ".profile-line:last-child .profile-apply");
    wait(
        editor,
        "document.querySelector('#count').textContent==='2개 켜짐'",
    );
    let before = std::fs::read(dir.join("mock-hosts")).unwrap();
    click(editor, ".toggle[aria-label=Session]");
    wait(
        panel,
        "document.querySelector('.profile-line:last-child small')?.textContent==='일부 적용 · 1/2'",
    );
    click(editor, ".toggle[aria-label=Session]");
    wait(
        panel,
        "document.querySelector('.profile-line:last-child small')?.textContent==='적용됨 · 2/2'",
    );
    tray_click(panel, true);
    click(panel, ".profile-apply");
    wait(panel,"document.querySelector('.replacement li')?.textContent==='Session' && document.querySelector('.replacement strong')?.textContent==='Copy'");
    click(panel, ".replacement button");
    wait(panel,"!document.querySelector('dialog') && document.querySelector('.profile-apply[aria-current=true] .name')?.textContent==='Local'");
    click(panel, ".profile-apply");
    click(panel, ".replacement .primary");
    for window in [editor, panel] {
        wait(window,"document.querySelector('.profile-apply[aria-current=true] .name')?.textContent==='QA' && document.querySelector('.profile-line small')?.textContent==='적용됨 · 2/2' && document.querySelector('.profile-line:last-child small')?.textContent==='일부 적용 · 1/2'");
    }
    assert_eq!(std::fs::read(dir.join("mock-hosts")).unwrap(), before);
    check_profile_group(editor, panel);
    click(panel, "#manage");
    wait(editor, "document.hasFocus()");
    // 같은 구성을 가리키는 임시 프로필을 편집하고 지워도 세트가 남는다.
    click(editor, ".new-profile");
    eval(
        editor,
        "document.querySelector('.profile-name').value='Color';true",
    );
    click(editor, ".members label:first-child input");
    click(editor, ".profile-editor .primary");
    wait(
        panel,
        "!!document.querySelector('.profile-line:last-child .profile-dot.unset')",
    );
    for n in 1..=8 {
        click(editor, ".profile-line:last-child .profile-edit");
        let selector = format!(".swatches button:nth-child({n})");
        click(editor, &selector);
        let expected = eval(
            editor,
            &format!("document.querySelector('{selector} .profile-dot').style.backgroundColor"),
        );
        click(editor, ".profile-editor .primary");
        for window in [editor, panel] {
            wait(window,&format!("document.querySelector('.profile-line:last-child .profile-dot')?.style.backgroundColor==={expected}"));
        }
    }
    click(editor, ".profile-line:last-child .profile-edit");
    click(editor, ".profile-editor .danger");
    click(editor, "dialog:not(.profile-editor) .danger");
    for window in [editor, panel] {
        wait(window,"document.querySelectorAll('.profile-line').length===2 && document.querySelectorAll('nav .block').length===4 && document.querySelector('#count').textContent==='0개 켜짐'");
    }
    println!(
        "PASS: palette changes in both windows, unset, warning and deletion without deleting sets"
    );
    println!("PASS: profile progress, queued change, auth cancellation, manual toggle, shared Hosts, switch and selection in both windows");
}
