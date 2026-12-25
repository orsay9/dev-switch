// 별도 빌드에서만 실행한다. 실제 데모 사본 대신 매번 빈 임시 폴더를 쓴다.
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
    for phase in ["first", "restart"] {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .env("DEVSWITCH_SMOKE_DIR", dir.path())
            .env("DEVSWITCH_SMOKE_PHASE", phase)
            .status()
            .unwrap();
        assert!(status.success(), "smoke: {phase}");
    }
}

pub fn prepare(app: &tauri::App) -> std::io::Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("DEVSWITCH_SMOKE_DIR").unwrap()).canonicalize()?;
    assert!(dir.starts_with(std::env::temp_dir().canonicalize()?));
    let path = dir.join("demo/config.json");
    let handle = app.handle().clone();
    thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            thread::sleep(Duration::from_secs(1));
            let panel = handle.get_webview_window("switcher").unwrap();
            let editor = handle.get_webview_window("manager").unwrap();
            wait(&editor, "!!document.querySelector('.dashboard .set-line') && !document.querySelector('fieldset')");
            assert!(editor.is_visible().unwrap() && !panel.is_visible().unwrap());
            check_dock(&editor, true);
            editor.close().unwrap();
            check_dock(&editor, false);
            assert!(!editor.is_visible().unwrap());
            println!("PASS: launch dashboard, close to menu bar with Dock hidden");
            tray_click(&panel, true);
            tray_click(&panel, false);
            tray_click(&panel, true);
            if std::env::var("DEVSWITCH_SMOKE_PHASE").unwrap() == "restart" {
                wait(&panel, "document.querySelectorAll('.toggle:not(:disabled)').length===4 && document.querySelectorAll('nav .name')[3]?.textContent==='Smoke' && !document.body.innerText.includes('확인 필요') && document.querySelector('#count').textContent==='0개 켜짐'");
                println!("PASS: fresh process retained edits and reset switches");
                click(&panel, "#manage");
                wait(
                    &editor,
                    "document.hasFocus() && !document.querySelector('#mode').disabled",
                );
                click(&editor, "#mode");
                click(&editor, "dialog .danger");
                wait(
                    &editor,
                    "!!document.querySelector('.live') && !!document.querySelector('.dashboard .empty') && !document.querySelector('.pick')",
                );
                click(&editor, "#zsh");
                click(&editor, "dialog .danger");
                wait(
                    &editor,
                    "document.querySelector('#zsh').textContent.includes('해제')",
                );
                assert!(dir.join(".zshrc").is_file());
                click(&editor, "#zsh");
                click(&editor, "dialog .danger");
                wait(
                    &editor,
                    "!document.querySelector('#zsh').textContent.includes('해제')",
                );
                assert!(!dir.join(".zshrc").exists());
                println!("PASS: zsh opt-in and removal (temporary home)");
                click(&editor, ".create");
                eval(&editor,"document.querySelector('.title input').value='Session';document.querySelector('.pair input').value='DEVSWITCH_TEST';true");
                click(&editor, ".primary");
                wait(&editor,"document.querySelectorAll('.pick').length===1 && document.querySelectorAll('.title .toggle').length===1");
                tray_click(&panel, true);
                wait(&panel,"document.querySelectorAll('.toggle').length===1 && !!document.querySelector('.live')");
                click(&panel, ".toggle");
                wait(&editor, "document.querySelector('fieldset').disabled");
                click(&panel, "#off");
                wait(&editor, "!document.querySelector('fieldset').disabled");
                println!("PASS: separate Mac collection, save, toggle, restore (memory)");
                click(&editor, "#add");
                eval(&editor,"document.querySelector('.title input').value='Local API';document.querySelector('select').value='hosts';document.querySelector('select').dispatchEvent(new Event('change'));document.querySelector('textarea').value='127.0.0.1 smoke.test';true");
                click(&editor, ".primary");
                wait(&editor, "document.querySelectorAll('.pick').length===2");
                click(&editor, ".title .toggle");
                wait(&editor, "document.querySelector('fieldset').disabled");
                let file = dir.join("session/mock-hosts");
                assert!(std::fs::read_to_string(&file)
                    .unwrap()
                    .contains("smoke.test"));
                click(&panel, "#off");
                wait(&editor, "!document.querySelector('fieldset').disabled");
                assert_eq!(std::fs::read(&file).unwrap(), b"127.0.0.1 localhost");
                println!("PASS: Hosts editor, apply and restore (temporary file)");
                click(&editor, "#add");
                eval(&editor, "const kind = document.querySelector('.title select'); kind.value='keychain'; kind.dispatchEvent(new Event('change')); true");
                eval(&editor,"document.querySelector('.title input').value='Vault';document.querySelector('.secret input').value='API_TOKEN';true");
                click(&editor, ".primary");
                wait(&editor, "!!document.querySelector('.register')");
                click(&editor, ".register");
                wait(&editor, "!!document.querySelector('.replace') && !document.querySelector('.testing button') && document.querySelector('details input:last-of-type').value.length===64");
                click(&editor, ".secret > details > summary");
                click(&editor, ".access-guide summary");
                wait(&editor, "document.querySelector('.access-guide').innerText.includes('DevSwitch · API_TOKEN')");
                click(&editor, ".open-keychain");
                wait(
                    &editor,
                    "document.querySelector('output').innerText.includes('DevSwitch를 검색하세요')",
                );
                click(&editor, ".replace");
                wait(
                    &editor,
                    "document.querySelector('output').innerText.includes('저장했습니다')",
                );
                wait(&panel, "document.querySelectorAll('.toggle').length===2 && document.querySelector('.summary.keychain .name')?.textContent==='Vault' && document.querySelector('.summary.keychain .state').textContent==='등록됨' && !document.body.innerText.includes('API_TOKEN') && !document.querySelector('.summary button')");
                click(&editor, ".unregister");
                wait(
                    &editor,
                    "document.querySelector('.secret').innerText.includes('미등록') && !document.querySelector('.open-keychain')",
                );
                println!("PASS: Keychain add, replace, no switch and unregister (memory)");
                wait(
                    &panel,
                    "document.querySelector('.summary.keychain .state')?.textContent==='미등록'",
                );
                click(&editor, "#add");
                wait(&editor, "!document.querySelector('option[value=tcp]')");
                eval(&editor, "document.querySelector('.title input').value='VIP';document.querySelector('select').value='proxy';document.querySelector('select').dispatchEvent(new Event('change'));true");
                wait(&editor,"!document.querySelector('fieldset select') && document.querySelectorAll('.proxy input').length===4");
                eval(&editor,"['db.example.test','3306','2001:db8::10','13306'].forEach((v,i)=>document.querySelectorAll('.proxy input')[i].value=v);true");
                click(&editor, ".primary");
                wait(&editor, "document.querySelector('.selected').innerText.includes('저장 전용') && !document.querySelector('.testing button')");
                wait(&editor, "Array.from(document.querySelectorAll('.proxy input'),e=>e.value).join('|')==='db.example.test|3306|2001:db8::10|13306' && document.querySelector('.set-help').innerText.includes('모든 앱')");
                wait(&panel, "document.querySelector('.summary.proxy .name')?.textContent==='VIP' && document.querySelector('.summary.proxy .state').textContent==='저장됨 · 미적용' && !document.querySelector('.summary button') && !document.body.innerText.includes('db.example.test') && document.querySelector('#count').textContent==='0개 켜짐'");
                let port = std::net::TcpListener::bind("127.0.0.1:0")
                    .unwrap()
                    .local_addr()
                    .unwrap()
                    .port();
                eval(&editor,&format!("document.querySelector('.proxy input').value='192.0.2.1';document.querySelectorAll('.proxy input')[1].value='{port}';true"));
                click(&editor, ".primary");
                wait(&panel, "document.querySelectorAll('.toggle').length===3 && !document.body.innerText.includes('다른 포트')");
                click(&panel, ".toggle[aria-label=VIP]");
                wait(&panel, "document.querySelector('.toggle[aria-label=VIP]')?.getAttribute('aria-checked')==='true'");
                click(&panel, "#off");
                wait(&panel, "document.querySelector('.toggle[aria-label=VIP]')?.getAttribute('aria-checked')==='false' && !document.querySelector('.toggle[aria-label=VIP]').disabled");
                println!("PASS: Transparent Proxy switch and restore (mock alias)");
                return;
            }
            wait(&panel, "document.querySelectorAll('.toggle').length===3");
            click(&panel, ".toggle");
            wait(
                &panel,
                "document.querySelector('#count').textContent==='1개 켜짐'",
            );
            click(&panel, ".block:nth-of-type(2) .toggle");
            wait(
                &panel,
                "document.querySelector('output').innerText.includes('변경 실패') && !document.querySelector('nav').innerText.includes('api.devswitch.test')",
            );
            click(&panel, "#manage");
            wait(&editor,"document.querySelectorAll('.pick').length===4 && document.querySelector('.stats .active strong')?.textContent==='1'");
            check_dock(&editor, true);
            click(&editor, ".stats .active");
            wait(&editor, "document.querySelectorAll('.set-line').length===1");
            click(&editor, ".open-set");
            wait(&editor, "document.querySelector('fieldset')?.disabled");
            click(&editor, "#home");
            wait(&editor, "document.querySelectorAll('.set-line').length===4");
            click(&editor, ".dashboard .toggle");
            wait(
                &panel,
                "document.querySelector('#count').textContent==='0개 켜짐'",
            );
            click(&editor, ".dashboard .toggle");
            wait(
                &panel,
                "document.querySelector('#count').textContent==='1개 켜짐'",
            );
            assert!(editor.is_visible().unwrap());
            editor.close().unwrap();
            let start = Instant::now();
            while editor.is_visible().unwrap() {
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(50));
            }
            tray_click(&panel, true);
            click(&panel, "#manage");
            wait(
                &editor,
                "document.hasFocus() && document.querySelector('#count').textContent==='1개 켜짐'",
            );
            click(&editor, ".create");
            eval(&editor,"document.querySelector('.title input').value='Smoke';document.querySelector('textarea').value='127.0.0.1 demo.test';document.querySelector('textarea').dispatchEvent(new Event('input',{bubbles:true}));true");
            click(&editor, "#home");
            click(&editor, "dialog button");
            wait(
                &editor,
                "document.querySelector('.title input')?.value==='Smoke'",
            );
            click(&editor, ".primary");
            wait(&editor, "document.querySelectorAll('.pick').length===5");
            click(&editor, ".testing summary");
            click(&editor, ".testing button:nth-of-type(1)");
            wait(
                &editor,
                "document.querySelector('.testing').innerText.includes('복원했습니다')",
            );
            click(&editor, ".testing summary");
            click(&editor, ".testing button:nth-of-type(2)");
            wait(
                &editor,
                "document.querySelector('.selected').innerText.includes('확인 필요')",
            );
            click(&editor, "#home");
            click(&editor, ".stats .issues");
            wait(&editor, "document.querySelectorAll('.set-line').length===1 && document.querySelector('.open-set').innerText.includes('Smoke')");
            println!("PASS: dashboard filters, switch sync and unsaved draft protection");
            tray_click(&panel, true);
            wait(&panel,"document.querySelectorAll('.toggle').length===3 && document.querySelector('.block:last-child .state')?.textContent==='확인 필요'");
            click(&panel, "#off");
            wait(
                &panel,
                "document.querySelector('#count').textContent==='0개 켜짐'",
            );
            wait(
                &panel,
                "document.querySelector('output').innerText.includes('변경 실패')",
            );
            click(&panel, ".toggle");
            wait(
                &panel,
                "document.querySelector('#count').textContent==='1개 켜짐'",
            );
            eval(
                &panel,
                "document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));true",
            );
            thread::sleep(Duration::from_millis(400));
            assert!(!panel.is_visible().unwrap());
            click(&editor, ".stats .all");
            click(&editor, ".reorder");
            eval(
                &editor,
                r#"(() => {
              const list = document.querySelectorAll('.set-line');
              const dataTransfer = new DataTransfer();
              for (const [index, type] of [[0,'dragstart'],[1,'dragover'],[1,'drop']])
                list[index].dispatchEvent(new DragEvent(type,{dataTransfer,bubbles:true,cancelable:true}));
              return true;
            })()"#,
            );
            wait(&editor,"document.querySelector('.pick .name')?.textContent==='QA API' && !document.querySelector('main').inert");
            wait(&panel,"document.querySelector('nav .name')?.textContent==='QA API' && document.querySelectorAll('.toggle')[1].getAttribute('aria-checked')==='true'");
            click(&editor, ".set-line:last-child .move");
            wait(
                &editor,
                "document.querySelectorAll('.pick .name')[3]?.textContent==='Smoke'",
            );
            wait(
                &panel,
                "document.querySelectorAll('nav .name')[3]?.textContent==='Smoke'",
            );
            click(&editor, ".reorder");
            wait(
                &editor,
                "document.querySelectorAll('.open-set .name')[3]?.textContent==='Smoke'",
            );
            println!("PASS: custom order sync, WebView open, toggle, close/reopen, create, disable all, Escape");
        }));
        handle.exit(if result.is_ok() { 0 } else { 1 });
    });
    Ok(path)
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
fn click(window: &WebviewWindow, selector: &str) {
    wait(window, "!document.querySelector('main').inert");
    assert_eq!(
        eval(
            window,
            &format!("document.querySelector('{selector}').click();true")
        ),
        "true"
    );
}

// 합성 이벤트는 앱 자신의 상태 막대 창으로만 전달한다. 전역 마우스는 이동하지 않는다.
fn tray_click(panel: &WebviewWindow, open: bool) {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::{MainThreadMarker, NSPoint};
    let tray = panel.app_handle().tray_by_id("devswitch").unwrap();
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
    while panel.is_visible().unwrap() != open || (open && !panel.is_focused().unwrap()) {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "tray click: expected open={open}"
        );
        thread::sleep(Duration::from_millis(50));
    }
    if open {
        let scale = panel.scale_factor().unwrap();
        let rect = tray.rect().unwrap().unwrap();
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
