//! macOS 顶层可见窗口枚举实现（复用跨平台 `xcap::Window`）。

use rustpin_core::PhysicalRect;
use xcap::Window;

use crate::traits::SnapWindow;

fn window_of_view(ns_view: *mut core::ffi::c_void) -> *mut objc2::runtime::AnyObject {
    if ns_view.is_null() {
        return core::ptr::null_mut();
    }
    let view = ns_view.cast::<objc2::runtime::AnyObject>();
    unsafe { objc2::msg_send![view, window] }
}

/// 将截图蒙层/悬浮工具栏提升到菜单栏、全屏应用与其他 Space 之上。
pub fn configure_overlay_window(ns_view: *mut core::ffi::c_void) {
    let window = window_of_view(ns_view);
    if window.is_null() {
        return;
    }
    unsafe {
        let _: () = objc2::msg_send![window, setLevel: 1000isize];
        // CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenAuxiliary
        let _: () = objc2::msg_send![window, setCollectionBehavior: 337usize];
        let _: () = objc2::msg_send![window, setHidesOnDeactivate: false];
        let _: () = objc2::msg_send![window, setHasShadow: false];
    }
}

/// 镂空选区边框：同样跨 Space/全屏置顶，同时透传鼠标事件。
pub fn configure_passthrough_window(ns_view: *mut core::ffi::c_void) {
    let window = window_of_view(ns_view);
    if window.is_null() {
        return;
    }
    configure_overlay_window(ns_view);
    unsafe {
        let _: () = objc2::msg_send![window, setIgnoresMouseEvents: true];
    }
}

pub fn enumerate_visible_windows(virtual_bounds: PhysicalRect) -> Vec<SnapWindow> {
    let self_pid = std::process::id();
    let Ok(windows) = Window::all() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(windows.len());
    for win in windows {
        if win.is_minimized().unwrap_or(true) {
            continue;
        }
        if win.pid().unwrap_or(0) == self_pid {
            continue;
        }
        let (Ok(x), Ok(y), Ok(w), Ok(h)) = (win.x(), win.y(), win.width(), win.height()) else {
            continue;
        };
        let raw = PhysicalRect::new(x, y, w, h);
        let Some(clipped) = virtual_bounds.intersect(&raw) else {
            continue;
        };
        if clipped.width >= 16 && clipped.height >= 16 {
            out.push(SnapWindow {
                handle: win.id().unwrap_or(0) as isize,
                bounds: clipped,
                elements: Vec::new(),
            });
        }
    }
    out
}
