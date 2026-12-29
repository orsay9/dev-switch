mod config;
mod environment;
mod hosts;
mod proxy;
mod session;
#[cfg(feature = "smoke")]
mod smoke;
mod tray;

use config::{Result, Set};
#[cfg(not(feature = "smoke"))]
use environment::Launchctl as Backend;
#[cfg(feature = "smoke")]
use smoke::Memory as Backend;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tokio::sync::Mutex;

struct Workspace {
    home: std::path::PathBuf,
    session: session::Session<Backend>,
}
type Shared = Arc<Mutex<Result<Workspace>>>;
const WORKER_ERROR: &str = "작업 중 오류가 발생했습니다. 앱을 다시 시작하세요.";
const BUSY: &str = "다른 작업이 진행 중입니다. 다시 시도하세요.";

#[tauri::command]
async fn snapshot(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Shared>,
) -> Result<session::Snapshot> {
    // 오래 걸리는 인증 뒤에 창별 조회를 쌓지 않는다.
    let guard = Arc::clone(state.inner())
        .try_lock_owned()
        .map_err(|_| "SESSION_BUSY")?;
    let handle = app.clone();
    let manager = window.label() == "manager";
    tauri::async_runtime::spawn_blocking(move || {
        let mut result = guard
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|ws| ws.session.snapshot(&ws.home));
        if let Ok(snapshot) = &mut result {
            snapshot.default_account = manager.then(session::secrets::default_account);
        }
        // 잠금을 놓기 전에 표시 요청만 순서대로 보낸다. AppKit 작업은 기다리지 않는다.
        tray::update(&handle, result.as_ref().ok());
        result
    })
    .await
    .map_err(|_| {
        tray::update(&app, None);
        WORKER_ERROR
    })?
}

// 상태 갱신이나 메뉴 막대 조회에는 평문을 보내지 않는다.
#[tauri::command]
async fn plain_value(
    window: tauri::WebviewWindow,
    state: State<'_, Shared>,
    id: String,
    key: String,
) -> Result<String> {
    if window.label() != "manager" {
        return Err("설정 관리에서만 가능합니다.".into());
    }
    let guard = Arc::clone(state.inner()).lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let ws = guard.as_ref().map_err(Clone::clone)?;
        ws.session.plain_value(&id, &key)
    })
    .await
    .map_err(|_| WORKER_ERROR)?
}

#[tauri::command]
async fn preview_dotenv(
    window: tauri::WebviewWindow,
    text: String,
    existing: Vec<String>,
) -> Result<Vec<session::dotenv::Entry>> {
    if window.label() != "manager" {
        return Err("설정 관리에서만 가능합니다.".into());
    }
    session::dotenv::parse(&text, &existing)
}

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Change {
    ApplyProfile {
        id: String,
        target: bool,
    },
    Profile {
        id: String,
        draft: Option<config::Profile>,
    },
    MoveProfile {
        id: String,
        to: String,
    },
    Move {
        id: String,
        to: String,
    },
    Switch {
        id: String,
        target: bool,
    },
    Replace {
        token: String,
    },
    Cancel {
        token: String,
    },
    Acknowledge {
        token: String,
    },
    Edit {
        id: String,
        draft: Option<Set>,
    },
    Duplicate {
        source: String,
        draft: Set,
    },
    Disable,
    Zsh {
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
    request: Change,
) -> Result<Option<session::Proposal>> {
    let manager = window.label() == "manager";
    // 대기는 비동기로 하고, 획득한 잠금은 실제 변경이 끝날 때까지 작업 스레드가 소유한다.
    let mut guard = Arc::clone(state.inner()).lock_owned().await;
    let progress = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let ws = guard.as_mut().map_err(|e| e.clone())?;
        let s = &mut ws.session;
        let profile = match &request {
            Change::ApplyProfile { id, .. } => Some(id.as_str()),
            Change::Replace { token } => s.pending_profile(token),
            _ => None,
        };
        if let Some(id) = profile {
            let _ = progress.emit("profile-progress", id);
            let result = match request {
                Change::ApplyProfile { id, target } => s.switch_profile(&id, target),
                Change::Replace { token } => s.replace(token).map(|()| None),
                _ => unreachable!(),
            };
            let _ = progress.emit("profile-progress", ());
            return result;
        }
        match request {
            Change::Profile { id, draft } if manager => s.edit_profile(&id, draft),
            Change::MoveProfile { id, to } if manager => s.move_profile(&id, &to),
            Change::Move { id, to } if manager => s.move_set(&id, &to),
            Change::Switch { id, target: true } => return s.activate(&id),
            Change::Switch { id, target: false } => s.switch(&id, false),
            Change::Replace { token } => s.replace(token),
            Change::Cancel { token } => {
                s.cancel_choice(&token);
                Ok(())
            }
            Change::Acknowledge { token } if manager => s.acknowledge(&token),
            Change::Edit { id, draft } if manager => s.edit(id, draft),
            Change::Duplicate { source, draft } if manager => s.duplicate(&source, draft),
            Change::Disable => s.disable_all(),
            Change::Zsh { target } if manager => s.configure_zsh(&ws.home, target),
            Change::Forget { id } => s.forget(&id),
            _ => Err("설정 관리에서만 가능합니다.".into()),
        }?;
        Ok(None)
    })
    .await
    .map_err(|_| WORKER_ERROR)?;
    let _ = app.emit("changed", ());
    result
}

#[tauri::command]
async fn secret(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, Shared>,
    id: String,
    key: String,
    op: session::secrets::Operation,
    migration_account: Option<String>,
) -> Result<()> {
    if window.label() != "manager" {
        return Err("설정 관리에서만 가능합니다.".into());
    }
    // 인증 대기 중에도 조회와 중복 요청에 즉시 응답한다. AppKit 입력만 메인 스레드에서 처리한다.
    let mut guard = Arc::clone(state.inner())
        .try_lock_owned()
        .map_err(|_| BUSY)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let ws = guard.as_mut().map_err(|e| e.clone())?;
        ws.session.change_secret(&id, &key, op, migration_account)
    })
    .await
    .map_err(|_| WORKER_ERROR)?;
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
        tauri::async_runtime::spawn_blocking(|| {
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
            opened
                .then_some(())
                .ok_or("Spotlight에서 ‘키체인 접근’을 검색해 직접 열어주세요.")
        })
        .await
        .map_err(|_| WORKER_ERROR)??;
    }
    Ok(())
}

#[tauri::command]
fn manage(app: AppHandle) -> Result<()> {
    let manager = app
        .get_webview_window("manager")
        .ok_or("설정 창이 없습니다.")?;
    hide_panel(app.clone());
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
        let _ = tray::hide(&panel);
    }
}

#[tauri::command]
async fn quit(
    app: AppHandle,
    state: State<'_, Shared>,
    acknowledge_vip: Option<bool>,
) -> Result<()> {
    match try_quit(app.clone(), state, acknowledge_vip == Some(true)).await? {
        None => Ok(()),
        Some(issue) => Err(report_quit_failure(app, issue, false)),
    }
}

async fn try_quit(
    app: AppHandle,
    state: State<'_, Shared>,
    acknowledge_vip: bool,
) -> Result<Option<session::QuitFailure>> {
    let mut guard = Arc::clone(state.inner())
        .try_lock_owned()
        .map_err(|_| BUSY)?;
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(ws) = guard.as_mut() {
            if let Err(issue) = ws.session.prepare_quit(acknowledge_vip) {
                return Some(issue);
            }
        }
        *guard = Err("종료 중입니다.".into());
        app.exit(0);
        None
    })
    .await
    .map_err(|_| WORKER_ERROR.into())
}

// 사용자 종료(⌘Q 등)도 트레이와 같은 검사 후에만 프로그램 종료를 요청한다.
fn request_quit(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        match try_quit(app.clone(), app.state::<Shared>(), false).await {
            Ok(Some(issue)) => {
                report_quit_failure(app, issue, true);
            }
            Err(reason) => show_quit_warning(app, &reason),
            Ok(None) => {}
        }
    });
}

fn report_quit_failure(app: AppHandle, issue: session::QuitFailure, system: bool) -> String {
    let _ = app.emit("changed", ());
    let (reason, show_manager) = match issue {
        session::QuitFailure::Vip(reason) => (format!("VIP_PENDING {reason}"), system),
        // 관리자 인증 중 메뉴가 닫혀도 복원 실패 안내를 볼 수 있게 한다.
        session::QuitFailure::Restore(reason) => (
            format!("종료 보류 · {reason} · 설정 관리에서 확인 후 다시 종료하세요."),
            true,
        ),
    };
    if show_manager {
        show_quit_warning(app, &reason);
    }
    reason
}

fn show_quit_warning(app: AppHandle, reason: &str) {
    let _ = manage(app.clone());
    let _ = app.emit_to("manager", "quit-warning", reason);
}

fn main() {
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
            let path = app.path().app_data_dir()?;
            #[cfg(feature = "smoke")]
            let path = smoke::prepare(app)?;
            #[cfg(not(feature = "smoke"))]
            let home = app.path().home_dir()?;
            #[cfg(feature = "smoke")]
            let home = path.ancestors().nth(4).unwrap().to_owned();
            #[cfg(not(feature = "smoke"))]
            let session = session::Session::open_app(&path, &home, Backend::default());
            #[cfg(feature = "smoke")]
            let session =
                session::Session::open(path, Backend::default()).and_then(|mut session| {
                    session.seed_legacy_fixture()?;
                    Ok(session)
                });
            let workspace = session.map(|session| Workspace { session, home });
            app.manage(Arc::new(Mutex::new(workspace)));
            tray::install(app)?;
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if window.label() == "switcher" {
                    hide_panel(window.app_handle().clone());
                } else if window.hide().is_ok() && window.label() == "manager" {
                    #[cfg(target_os = "macos")]
                    let _ = window
                        .app_handle()
                        .set_activation_policy(tauri::ActivationPolicy::Accessory);
                }
            }
            WindowEvent::Focused(false) if window.label() == "switcher" => {
                hide_panel(window.app_handle().clone());
            }
            WindowEvent::Focused(true) => {
                let _ = window.emit_to(window.label(), "changed", ());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            plain_value,
            preview_dotenv,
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
            if let tauri::RunEvent::ExitRequested {
                code: None,
                ref api,
                ..
            } = event
            {
                api.prevent_exit();
                request_quit(app.clone());
            }
            #[cfg(target_os = "macos")]
            if matches!(event, tauri::RunEvent::Reopen { .. }) {
                let _ = manage(app.clone());
            }
        });
}
