//! macOS 顶层可见窗口枚举实现（CoreGraphics `CGWindowListCopyWindowInfo`）。

use core_foundation::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
use core_foundation::base::CFRelease;
use core_foundation::dictionary::{CFDictionaryGetValue, CFDictionaryRef};
use core_foundation::number::{kCFNumberSInt32Type, CFNumberGetValue, CFNumberRef};
use core_foundation::string::CFStringRef;
use core_graphics::geometry::CGRect;
use core_graphics::window::{
    kCGNullWindowID, kCGWindowBounds, kCGWindowLayer, kCGWindowListExcludeDesktopElements,
    kCGWindowListOptionOnScreenOnly, kCGWindowNumber, kCGWindowOwnerPID, kCGWindowSharingState,
    CGWindowListCopyWindowInfo,
};
use rustshot_core::PhysicalRect;

use super::display;
use crate::traits::SnapWindow;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGRectMakeWithDictionaryRepresentation(
        dictionary: CFDictionaryRef,
        rect: *mut CGRect,
    ) -> bool;
}

/// 一个本进程之外、当前在屏的普通层级窗口（物理像素边界）。
pub(super) struct MacWindow {
    pub(super) id: u32,
    pub(super) pid: u32,
    pub(super) bounds: PhysicalRect,
}

unsafe fn dict_i32(dict: CFDictionaryRef, key: CFStringRef) -> Option<i32> {
    unsafe {
        let value: CFNumberRef = CFDictionaryGetValue(dict, key.cast()).cast();
        if value.is_null() {
            return None;
        }
        let mut out = 0i32;
        CFNumberGetValue(value, kCFNumberSInt32Type, (&mut out as *mut i32).cast()).then_some(out)
    }
}

/// 通过 CoreGraphics 枚举当前在屏的顶层应用窗口，并将逻辑坐标换算到统一定位物理像素坐标系。
pub(super) fn cg_visible_windows() -> Vec<MacWindow> {
    unsafe {
        let array: CFArrayRef = CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID,
        );
        if array.is_null() {
            return Vec::new();
        }
        let count = CFArrayGetCount(array);
        let mut out = Vec::with_capacity(count.max(0) as usize);
        for idx in 0..count {
            let dict: CFDictionaryRef = CFArrayGetValueAtIndex(array, idx).cast();
            if dict.is_null() {
                continue;
            }
            if dict_i32(dict, kCGWindowSharingState).unwrap_or(0) <= 0 {
                continue;
            }
            if dict_i32(dict, kCGWindowLayer).unwrap_or(0) != 0 {
                continue;
            }
            let (Some(id), Some(pid)) = (
                dict_i32(dict, kCGWindowNumber),
                dict_i32(dict, kCGWindowOwnerPID),
            ) else {
                continue;
            };
            let bounds_ref = CFDictionaryGetValue(dict, kCGWindowBounds.cast());
            if bounds_ref.is_null() {
                continue;
            }
            let mut rect = CGRect::default();
            if !CGRectMakeWithDictionaryRepresentation(bounds_ref.cast(), &mut rect)
                || rect.size.width <= 0.0
                || rect.size.height <= 0.0
            {
                continue;
            }
            let (px, py) = display::point_to_physical(rect.origin.x, rect.origin.y);
            let (ex, ey) = display::point_to_physical(
                rect.origin.x + rect.size.width,
                rect.origin.y + rect.size.height,
            );
            let left = px.round() as i32;
            let top = py.round() as i32;
            let right = ex.round() as i32;
            let bottom = ey.round() as i32;
            if right <= left || bottom <= top {
                continue;
            }
            out.push(MacWindow {
                id: id as u32,
                pid: pid as u32,
                bounds: PhysicalRect::from_ltrb(left, top, right, bottom),
            });
        }
        CFRelease(array.cast());
        out
    }
}

fn snap_windows_from(
    windows: &[MacWindow],
    virtual_bounds: PhysicalRect,
    self_pid: u32,
) -> Vec<SnapWindow> {
    let mut out = Vec::with_capacity(windows.len());
    for win in windows {
        if win.pid == self_pid {
            continue;
        }
        let Some(clipped) = virtual_bounds.intersect(&win.bounds) else {
            continue;
        };
        if clipped.width >= 16 && clipped.height >= 16 {
            out.push(SnapWindow {
                handle: win.id as isize,
                bounds: clipped,
                elements: Vec::new(),
            });
        }
    }
    out
}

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
    let windows = cg_visible_windows();
    snap_windows_from(&windows, virtual_bounds, std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_windows_filters_self_small_outside_and_clips() {
        let bounds = PhysicalRect::new(0, 0, 1000, 1000);
        let windows = vec![
            MacWindow {
                id: 11,
                pid: 7,
                bounds: PhysicalRect::new(100, 100, 200, 150),
            },
            MacWindow {
                id: 12,
                pid: 42,
                bounds: PhysicalRect::new(150, 150, 100, 100),
            },
            MacWindow {
                id: 13,
                pid: 7,
                bounds: PhysicalRect::new(900, 900, 200, 200),
            },
            MacWindow {
                id: 14,
                pid: 7,
                bounds: PhysicalRect::new(10, 10, 10, 10),
            },
            MacWindow {
                id: 15,
                pid: 7,
                bounds: PhysicalRect::new(1200, 100, 50, 50),
            },
        ];
        let out = snap_windows_from(&windows, bounds, 42);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].handle, 11);
        assert_eq!(out[0].bounds, PhysicalRect::new(100, 100, 200, 150));
        assert_eq!(out[1].handle, 13);
        assert_eq!(out[1].bounds, PhysicalRect::new(900, 900, 100, 100));
    }
}
