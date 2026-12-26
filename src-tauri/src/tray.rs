use tauri::{
    image::Image,
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    LogicalPosition, Manager, PhysicalPosition, PhysicalSize, WebviewWindow,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Loading,
    Unavailable,
    Off,
    Active(usize),
    Warning { active: usize, issues: usize },
}

impl Status {
    fn from_counts(active: usize, issues: usize) -> Self {
        match (active, issues) {
            (0, 0) => Self::Off,
            (n, 0) => Self::Active(n),
            _ => Self::Warning { active, issues },
        }
    }

    fn tooltip(self) -> String {
        let state = match self {
            Self::Loading => "상태 확인 중".into(),
            Self::Unavailable => "상태 조회 실패 · 확인 필요".into(),
            Self::Off => "모두 꺼짐".into(),
            Self::Active(n) => format!("{n}개 켜짐"),
            Self::Warning { active, issues } => format!("확인 필요 {issues}건 · {active}개 켜짐"),
        };
        format!("DevSwitch · {state}")
    }

    // 단색 템플릿에서 두 스위치의 위치와 채움, 경고 표식을 구분한다.
    fn icon(self) -> Image<'static> {
        let mut pixels = vec![0u8; 36 * 36 * 4];
        for y in 0i32..36 {
            for x in 0i32..36 {
                let cy = if y < 18 { 10 } else { 26 };
                let d = (x - x.clamp(10, 25)).pow(2) + (y - cy).pow(2);
                let dot = |cx: i32| (x - cx).pow(2) + (y - cy).pow(2) <= 9;
                let ink = match self {
                    Self::Loading => [8, 18, 28]
                        .iter()
                        .any(|cx| (x - cx).pow(2) + (y - 18).pow(2) <= 6),
                    Self::Warning { .. } | Self::Unavailable => {
                        let radius = (x - 18).pow(2) + (y - 18).pow(2);
                        let mark = (16..=20).contains(&x)
                            && ((8..=20).contains(&y) || (24..=28).contains(&y));
                        radius <= 225 && !mark
                    }
                    Self::Active(_) if y < 18 => d <= 42 && !dot(24),
                    _ => (20..=42).contains(&d) || dot(11),
                };
                if ink {
                    pixels[((y * 36 + x) * 4 + 3) as usize] = 255;
                }
            }
        }
        Image::new_owned(pixels, 36, 36)
    }
}

// 두 창이 같은 결과를 조회해도 아이콘을 한 번만 교체한다.
struct Displayed(std::sync::Mutex<Option<Status>>);

pub fn update(app: &tauri::AppHandle, snapshot: Option<&crate::session::Snapshot>) {
    let status = snapshot.map_or(Status::Unavailable, |s| {
        let (active, issues) = s.counts();
        Status::from_counts(active, issues)
    });
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(tray) = handle.tray_by_id("devswitch") else {
            return;
        };
        let state = handle.state::<Displayed>();
        let mut displayed = state.0.lock().unwrap_or_else(|e| e.into_inner());
        if *displayed == Some(status) {
            return;
        }
        if tray.set_icon_templated(Some(status.icon())).is_ok()
            && tray.set_tooltip(Some(status.tooltip())).is_ok()
        {
            *displayed = Some(status);
        } else {
            *displayed = None;
            eprintln!("메뉴 막대 상태 표시 실패");
        }
    });
}

// macOS tray-icon은 물리 픽셀을 보내지만 Tao의 monitor_from_point는
// CGDisplayBounds(논리 좌표)와 비교한다. 같은 단위의 화면 경계를 직접 사용한다.
fn contains(
    origin: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    point: PhysicalPosition<i32>,
) -> bool {
    let x = point.x - origin.x;
    let y = point.y - origin.y;
    x >= 0 && y >= 0 && x < size.width as i32 && y < size.height as i32
}

fn place(panel: &WebviewWindow, rect: tauri::Rect) -> tauri::Result<()> {
    let monitors = panel.available_monitors()?;
    let target = monitors.iter().find_map(|screen| {
        let scale = screen.scale_factor();
        let pos = rect.position.to_physical::<i32>(scale);
        let size = rect.size.to_physical::<i32>(scale);
        let center = PhysicalPosition::new(pos.x + size.width / 2, pos.y + size.height / 2);
        contains(*screen.position(), *screen.size(), center).then_some((
            screen,
            center.x,
            pos.y + size.height,
        ))
    });
    let Some((screen, middle, bottom)) = target else {
        return panel.center();
    };
    let scale = screen.scale_factor();
    let area = screen.work_area();
    let window = panel.outer_size()?.to_logical::<f64>(panel.scale_factor()?);
    let fit = |v: f64, min: i32, span: u32, extent: f64| {
        let start = min as f64 / scale;
        v.clamp(start, (start + span as f64 / scale - extent).max(start))
    };
    let x = fit(
        middle as f64 / scale - window.width / 2.,
        area.position.x,
        area.size.width,
        window.width,
    );
    let y = fit(
        bottom as f64 / scale + 5.,
        area.position.y,
        area.size.height,
        window.height,
    );
    panel.set_position(LogicalPosition::new(x, y))
}

#[cfg(target_os = "macos")]
mod space;

pub fn hide(panel: &WebviewWindow) -> tauri::Result<()> {
    let result = panel.hide();
    #[cfg(target_os = "macos")]
    space::detach();
    result
}

fn toggle(panel: &WebviewWindow, rect: tauri::Rect) -> tauri::Result<()> {
    if panel.is_visible()? {
        return hide(panel);
    }
    if let Err(error) = place(panel, rect) {
        eprintln!("전환 창 위치 지정 실패: {error}");
        let _ = panel.center();
    }
    #[cfg(target_os = "macos")]
    space::attach(panel)?;
    if let Err(error) = panel.show().and_then(|_| panel.set_focus()) {
        let _ = hide(panel);
        return Err(error);
    }
    Ok(())
}

pub fn install(app: &tauri::App) -> tauri::Result<()> {
    app.manage(Displayed(std::sync::Mutex::new(Some(Status::Loading))));
    TrayIconBuilder::with_id("devswitch")
        .icon_templated(Status::Loading.icon())
        .tooltip(Status::Loading.tooltip())
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            else {
                return;
            };
            let Some(panel) = tray.app_handle().get_webview_window("switcher") else {
                eprintln!("전환 창을 찾지 못했습니다.");
                return;
            };
            if let Err(error) = toggle(&panel, rect) {
                eprintln!("전환 창 표시 상태 변경 실패: {error}");
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn warning_wins_over_active_and_unknown_is_never_off() {
        let off = Status::from_counts(0, 0);
        let active = Status::from_counts(2, 0);
        let warning = Status::from_counts(2, 1);
        assert_eq!(off, Status::Off);
        assert_eq!(active.tooltip(), "DevSwitch · 2개 켜짐");
        assert_eq!(warning.tooltip(), "DevSwitch · 확인 필요 1건 · 2개 켜짐");
        assert_eq!(
            warning.icon().rgba(),
            Status::from_counts(0, 1).icon().rgba()
        );
        assert_ne!(warning.icon().rgba(), active.icon().rgba());
        for status in [Status::Loading, Status::Unavailable, active, warning] {
            assert_ne!(off.icon().rgba(), status.icon().rgba());
            assert!(!status.tooltip().contains("모두 꺼짐"));
        }
    }
    #[test]
    fn tray_center_uses_physical_pixels_and_signed_origins() {
        let size = PhysicalSize::new(4112, 2658);
        let point = PhysicalPosition::new(2462, 39);
        assert!(contains(PhysicalPosition::new(0, 0), size, point));
        assert!(!contains(PhysicalPosition::new(-4112, 0), size, point));
        assert!(contains(
            PhysicalPosition::new(-4112, -80),
            size,
            PhysicalPosition::new(-10, -41)
        ));
        assert!(!contains(
            PhysicalPosition::new(-4112, 0),
            size,
            PhysicalPosition::new(0, 39)
        ));
    }
}
