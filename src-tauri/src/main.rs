mod config;
mod environment;
mod hosts;
mod proxy;
mod session;
#[cfg(feature = "smoke")]
mod smoke;
mod switching;
mod tray;

use config::{Result, Set};
#[cfg(not(feature = "smoke"))]
use environment::Launchctl as Backend;
#[cfg(feature = "smoke")]
use smoke::Memory as Backend;
use std::sync::Mutex;
use switching::{Demo, Trial};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

enum Mode {
    Demo(Demo),
    Live(session::Session<Backend>),
}
struct Workspace {
    auth: hosts::Authorization,
    demo_path: std::path::PathBuf,
    home: std::path::PathBuf,
    mode: Mode,
}
impl Workspace {
    fn open(demo_path: std::path::PathBuf, home: std::path::PathBuf) -> Result<Self> {
        let dir = demo_path.parent().unwrap();
        let auth = hosts::Authorization::default();
        let mode = if dir
            .join("use-session")
            .try_exists()
            .map_err(|_| "모드 확인 실패")?
        {
            Mode::Live(
                session::Session::open(dir.with_file_name("session"), Backend::default())?
                    .with_authorization(&auth),
            )
        } else {
            Mode::Demo(Demo::open(demo_path.clone())?)
        };
        Ok(Self {
            auth,
            demo_path,
            home,
            mode,
        })
    }
    fn set_live(&mut self, live: bool) -> Result<()> {
        let dir = self.demo_path.parent().unwrap();
        let marker = dir.join("use-session");
        self.mode = match (&self.mode, live) {
            (Mode::Demo(_), true) => {
                let session =
                    session::Session::open(dir.with_file_name("session"), Backend::default())?
                        .with_authorization(&self.auth);
                std::fs::write(marker, b"session").map_err(|_| "모드 저장 실패")?;
                Mode::Live(session)
            }
            (Mode::Live(session), false) => {
                if session.has_records() {
                    return Err("모두 끄고 미해결 기록을 확인하세요.".into());
                }
                let demo = Demo::open(self.demo_path.clone())?;
                std::fs::remove_file(marker).map_err(|_| "모드 저장 실패")?;
                Mode::Demo(demo)
            }
            _ => return Ok(()),
        };
        Ok(())
    }
}
type Shared = Mutex<Result<Workspace>>;

#[tauri::command]
async fn snapshot(state: State<'_, Shared>) -> Result<serde_json::Value> {
    let guard = state
        .lock()
        .map_err(|_| "상태 오류 · 앱을 다시 시작하세요.")?;
    let ws = guard.as_ref().map_err(Clone::clone)?;
    Ok(match &ws.mode {
        Mode::Demo(demo) => serde_json::json!({"live":false,"rows":demo.rows()}),
        Mode::Live(session) => {
            let state = session.zsh_status(&ws.home);
            serde_json::json!({"live":true,"rows":session.rows()?,"zsh":state.as_ref().ok(),"zshError":state.as_ref().err()})
        }
    })
}

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Change {
    Move {
        id: String,
        to: String,
    },
    Switch {
        id: String,
        target: bool,
        #[serde(default)]
        trial: Trial,
    },
    Edit {
        id: String,
        draft: Option<Set>,
    },
    Disable,
    Zsh {
        target: bool,
    },
    Mode {
        target: bool,
    },
    Forget {
        id: String,
    },
}

#[tauri::command]
async fn change(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Shared>,
    live: bool,
    request: Change,
) -> Result<()> {
    let result = {
        let mut guard = state
            .lock()
            .map_err(|_| "상태 오류 · 앱을 다시 시작하세요.")?;
        let ws = guard.as_mut().map_err(|e| e.clone())?;
        if live != matches!(ws.mode, Mode::Live(_)) {
            return Err("모드가 변경됐습니다. 다시 확인하세요.".into());
        }
        match (&mut ws.mode, request) {
            (mode, Change::Move { id, to }) if window.label() == "manager" => match mode {
                Mode::Demo(demo) => demo.move_set(&id, &to),
                Mode::Live(session) => session.move_set(&id, &to),
            },
            (_, Change::Mode { target }) => ws.set_live(target),
            (Mode::Demo(demo), Change::Switch { id, target, trial }) => {
                demo.switch(&id, target, trial)
            }
            (Mode::Demo(demo), Change::Edit { id, draft }) => demo.edit(id, draft),
            (Mode::Demo(demo), Change::Disable) => demo.disable_all(),
            (
                Mode::Live(s),
                Change::Switch {
                    id,
                    target,
                    trial: Trial::Normal,
                },
            ) => s.switch(&id, target),
            (Mode::Live(s), Change::Edit { id, draft }) => s.edit(id, draft),
            (Mode::Live(s), Change::Disable) => s.disable_all(),
            (Mode::Live(s), Change::Zsh { target }) if window.label() == "manager" => {
                s.configure_zsh(&ws.home, target)
            }
            (Mode::Live(s), Change::Forget { id }) => s.forget(&id),
            _ => Err("현재 모드에서는 지원하지 않습니다.".into()),
        }
    };
    let _ = app.emit("changed", ());
    result
}

// Synchronous Tauri commands run on the main thread for the native secure prompt.
#[tauri::command]
fn secret(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Shared>,
    id: String,
    key: String,
    op: session::secrets::Operation,
) -> Result<()> {
    if window.label() != "manager" {
        return Err("설정 관리에서만 가능합니다.".into());
    }
    let result = {
        let mut guard = state
            .try_lock()
            .map_err(|_| "다른 작업이 진행 중입니다. 다시 시도하세요.")?;
        let ws = guard.as_mut().map_err(|e| e.clone())?;
        let Mode::Live(s) = &mut ws.mode else {
            return Err("데모에서는 지원하지 않습니다.".into());
        };
        s.secret(&id, &key, op)
    };
    let _ = app.emit("changed", ());
    result
}

#[tauri::command]
async fn open_keychain_access(
    window: tauri::WebviewWindow,
    state: State<'_, Shared>,
) -> Result<()> {
    {
        let guard = state.try_lock().map_err(|_| "다른 작업이 진행 중입니다.")?;
        let ws = guard.as_ref().map_err(|e| e.clone())?;
        if window.label() != "manager" || !matches!(ws.mode, Mode::Live(_)) {
            return Err("Mac 세션의 설정 관리에서만 가능합니다.".into());
        }
    }
    // Only launch the system app. Never pass an item, search term or user-supplied path.
    #[cfg(not(feature = "smoke"))]
    {
        let paths = [
            "/System/Library/CoreServices/Applications/Keychain Access.app",
            "/System/Applications/Utilities/Keychain Access.app",
        ];
        let opened = paths
            .iter()
            .find(|path| std::path::Path::new(path).is_dir())
            .is_some_and(|path| {
                std::process::Command::new("/usr/bin/open")
                    .arg(path)
                    .status()
                    .is_ok_and(|status| status.success())
            });
        if !opened {
            return Err("Spotlight에서 ‘키체인 접근’을 검색해 직접 열어주세요.".into());
        }
    }
    Ok(())
}

#[tauri::command]
fn manage(app: AppHandle) -> Result<()> {
    let manager = app
        .get_webview_window("manager")
        .ok_or("설정 창이 없습니다.")?;
    if let Some(panel) = app.get_webview_window("switcher") {
        let _ = panel.hide();
    }
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Regular)
        .map_err(|_| "Dock 표시 실패")?;
    manager
        .unminimize()
        .and_then(|_| manager.show())
        .and_then(|_| manager.set_focus())
        .map_err(|_| "설정 창을 열지 못했습니다.".into())
}

#[tauri::command]
fn hide_panel(app: AppHandle) {
    if let Some(panel) = app.get_webview_window("switcher") {
        let _ = panel.hide();
    }
}

#[tauri::command]
fn quit(app: AppHandle, state: State<'_, Shared>) -> Result<()> {
    {
        let mut guard = state.lock().map_err(|_| "상태 오류")?;
        if let Ok(Workspace {
            mode: Mode::Live(session),
            ..
        }) = guard.as_mut()
        {
            session.stop_proxies()?;
        }
    }
    app.exit(0);
    Ok(())
}

fn main() {
    #[cfg(all(debug_assertions, not(any(test, feature = "smoke"))))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--verify-vip")) {
        if let Err(error) = proxy::verify::run() {
            eprintln!("FAIL: {error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--zsh-env")) {
        session::zsh::run(&Backend::default());
        return;
    }
    #[cfg(feature = "smoke")]
    if std::env::var_os("DEVSWITCH_SMOKE_DIR").is_none() {
        smoke::run_twice();
        return;
    }
    tauri::Builder::default()
        .setup(|app| {
            #[cfg(not(feature = "smoke"))]
            let path = app.path().app_data_dir()?.join("demo/config.json");
            #[cfg(feature = "smoke")]
            let path = smoke::prepare(app)?;
            #[cfg(not(feature = "smoke"))]
            let home = app.path().home_dir()?;
            #[cfg(feature = "smoke")]
            let home = path.parent().unwrap().parent().unwrap().to_owned();
            app.manage(Mutex::new(Workspace::open(path, home)));
            tray::install(app)?;
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if window.hide().is_ok() && window.label() == "manager" {
                    #[cfg(target_os = "macos")]
                    let _ = window
                        .app_handle()
                        .set_activation_policy(tauri::ActivationPolicy::Accessory);
                }
            }
            WindowEvent::Focused(false) if window.label() == "switcher" => {
                let _ = window.hide();
            }
            WindowEvent::Focused(true) => {
                let _ = window.emit_to(window.label(), "changed", ());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            change,
            secret,
            open_keychain_access,
            manage,
            hide_panel,
            quit
        ])
        .build(tauri::generate_context!())
        .expect("DevSwitch 시작 실패")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if matches!(event, tauri::RunEvent::Reopen { .. }) {
                let _ = manage(app.clone());
            }
        });
}
