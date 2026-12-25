// 다른 앱의 전체 화면 Space에 들어갈 수 있는 부모만 AppKit으로 만든다.
// 실제 입력과 포커스는 기존 Tauri 전환 창이 계속 처리한다.
use objc2::{rc::Retained, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSWindow, NSWindowCollectionBehavior as Behavior,
    NSWindowOrderingMode, NSWindowStyleMask,
};
use std::cell::Cell;

thread_local! {
    // AppKit 객체는 메인 스레드에 두고 전환 창이 열려 있는 동안만 소유한다.
    static PARENT: Cell<Option<Retained<NSPanel>>> = const { Cell::new(None) };
}

pub(super) fn attach(panel: &tauri::WebviewWindow) -> tauri::Result<()> {
    let main = MainThreadMarker::new().ok_or(tauri::Error::InvalidWindowHandle)?;
    detach();
    // SAFETY: 메인 스레드에서 살아 있는 Tauri 창의 NSWindow를 이 호출 동안만 빌린다.
    let child = unsafe { panel.ns_window()?.cast::<NSWindow>().as_ref() }
        .ok_or(tauri::Error::InvalidWindowHandle)?;
    let parent = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(main),
        child.frame(),
        NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    parent.setOpaque(false);
    parent.setBackgroundColor(Some(&NSColor::clearColor()));
    parent.setHasShadow(false);
    parent.setIgnoresMouseEvents(true);
    parent.setHidesOnDeactivate(false);
    parent.setLevel(child.level());
    let mut behavior = Behavior::CanJoinAllSpaces | Behavior::FullScreenAuxiliary;
    if objc2::available!(macos = 13.0) {
        behavior |= Behavior::CanJoinAllApplications;
    }
    parent.setCollectionBehavior(behavior);
    parent.orderFrontRegardless();
    // SAFETY: 새 부모와 별도의 전환 창을 한 번만 연결한다. 숨길 때 분리한다.
    unsafe { parent.addChildWindow_ordered(child, NSWindowOrderingMode::Above) };
    PARENT.set(Some(parent));
    Ok(())
}

pub(super) fn detach() {
    if let Some(parent) = PARENT.take() {
        if let Some(child) = parent
            .childWindows()
            .and_then(|windows| windows.firstObject())
        {
            parent.removeChildWindow(&child);
        }
        parent.orderOut(None);
    }
}
