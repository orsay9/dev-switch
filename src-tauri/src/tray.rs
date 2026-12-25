use tauri::{
    image::Image,
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    LogicalPosition, Manager, PhysicalPosition, PhysicalSize, WebviewWindow,
};

// 두 개의 스위치를 그린 메뉴 막대용 단색 템플릿.
fn icon() -> Image<'static> {
    let mut pixels = vec![0u8; 36 * 36 * 4];
    for y in 0i32..36 {
        for x in 0i32..36 {
            let (cy, cx) = if y < 18 { (10, 24) } else { (26, 11) };
            let d = (x - x.clamp(10, 25)).pow(2) + (y - cy).pow(2);
            if (20..=42).contains(&d) || (x - cx).pow(2) + (y - cy).pow(2) <= 9 {
                pixels[((y * 36 + x) * 4 + 3) as usize] = 255;
            }
        }
    }
    Image::new_owned(pixels, 36, 36)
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
    TrayIconBuilder::with_id("devswitch")
        .icon_templated(icon())
        .tooltip("DevSwitch")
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
