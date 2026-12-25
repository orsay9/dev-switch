mod config;
mod environment;
mod hosts;
mod proxy;
mod session;
#[cfg(feature = "smoke")]
mod smoke;
#[cfg(test)]
mod switching;
mod tray;

use config::{Result, Set};
#[cfg(not(feature = "smoke"))]
use environment::Launchctl as Backend;
#[cfg(feature = "smoke")]
use smoke::Memory as Backend;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

struct Workspace {
    home: std::path::PathBuf,
    session: session::Session<Backend>,
}
type Shared = Mutex<Result<Workspace>>;

#[tauri::command]
async fn snapshot(state: State<'_, Shared>) -> Result<serde_json::Value> {
    let guard = state
        .lock()
        .map_err(|_| "상태 오류 · 앱을 다시 시작하세요.")?;
    let ws = guard.as_ref().map_err(Clone::clone)?;
    let state = ws.session.zsh_status(&ws.home);
    Ok(
        serde_json::json!({"rows":ws.session.rows()?,"zsh":state.as_ref().ok(),"zshError":state.as_ref().err()}),
    )
}

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Change {
    Move { id: String, to: String },
    Switch { id: String, target: bool },
    Edit { id: String, draft: Option<Set> },
    Disable,
    Zsh { target: bool },
    Forget { id: String },
}

#[tauri::command]
async fn change(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Shared>,
    request: Change,
) -> Result<()> {
    let result = {
        let mut guard = state
            .lock()
            .map_err(|_| "상태 오류 · 앱을 다시 시작하세요.")?;
        let ws = guard.as_mut().map_err(|e| e.clone())?;
        let s = &mut ws.session;
        match request {
            Change::Move { id, to } if window.label() == "manager" => s.move_set(&id, &to),
            Change::Switch { id, target } => s.switch(&id, target),
            Change::Edit { id, draft } => s.edit(id, draft),
            Change::Disable => s.disable_all(),
            Change::Zsh { target } if window.label() == "manager" => {
                s.configure_zsh(&ws.home, target)
            }
            Change::Forget { id } => s.forget(&id),
            _ => Err("설정 관리에서만 가능합니다.".into()),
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
        ws.session.secret(&id, &key, op)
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
        guard.as_ref().map_err(Clone::clone)?;
        if window.label() != "manager" {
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
        if let Ok(ws) = guard.as_mut() {
            ws.session.stop_proxies()?;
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
            let path = app.path().app_data_dir()?.join("session");
            #[cfg(feature = "smoke")]
            let path = smoke::prepare(app)?;
            #[cfg(not(feature = "smoke"))]
            let home = app.path().home_dir()?;
            #[cfg(feature = "smoke")]
            let home = path.parent().unwrap().to_owned();
            let workspace = session::Session::open(path, Backend::default())
                .map(|session| Workspace { session, home });
            app.manage(Mutex::new(workspace));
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
