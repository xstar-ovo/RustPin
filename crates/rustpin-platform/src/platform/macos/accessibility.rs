//! macOS Accessibility（AXUIElement）控件树采集，用于截图吸附元素边界。
//!
//! 使用原生 ApplicationServices C API，避免在 `rustpin-platform` 内再引入整套
//! `objc2-application-services` 绑定；坐标从 AX 全局逻辑点换算为物理像素。

use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_void, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use core_graphics::geometry::{CGPoint, CGSize};
use rustpin_core::PhysicalRect;

use super::display;

const MAX_AX_WINDOWS: usize = 8;
const MAX_ELEMENTS_PER_WINDOW: usize = 800;
const MAX_TOTAL_ELEMENTS: usize = 2000;
const MAX_AX_DEPTH: u8 = 16;
const MAX_AX_BUDGET: Duration = Duration::from_millis(550);

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;

const AX_VALUE_CGPOINT_TYPE: u32 = 1;
const AX_VALUE_CGSIZE_TYPE: u32 = 2;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    static kAXWindowsAttribute: CFStringRef;
    static kAXChildrenAttribute: CFStringRef;
    static kAXPositionAttribute: CFStringRef;
    static kAXSizeAttribute: CFStringRef;

    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXValueGetValue(value: AXValueRef, kind: u32, out: *mut c_void) -> bool;

    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: isize) -> *const c_void;
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
}

extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
static PROMPTED: AtomicBool = AtomicBool::new(false);

pub fn is_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

fn request_trust_prompt() -> bool {
    let key = CFString::from_static_string("AXTrustedCheckOptionPrompt");
    let value = CFBoolean::true_value();
    let dict = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), value.as_CFType())]);
    unsafe { AXIsProcessTrustedWithOptions(dict.as_CFTypeRef().cast()) }
}

#[allow(dead_code)]
pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

pub fn collect_window_elements(
    targets: &[(isize, PhysicalRect)],
    cancel: &AtomicBool,
) -> Vec<Vec<PhysicalRect>> {
    let mut results = vec![Vec::new(); targets.len()];
    if targets.is_empty() || cancel.load(Ordering::Relaxed) {
        return results;
    }
    if !is_trusted() {
        if !PROMPTED.swap(true, Ordering::SeqCst) {
            let _ = request_trust_prompt();
        }
        return results;
    }

    let pid_by_handle: HashMap<isize, u32> = xcap::Window::all()
        .map(|windows| {
            windows
                .into_iter()
                .filter_map(|win| Some((win.id().ok()? as isize, win.pid().ok()?)))
                .collect()
        })
        .unwrap_or_default();
    if pid_by_handle.is_empty() {
        return results;
    }

    let deadline = Instant::now() + MAX_AX_BUDGET;
    let mut total_collected = 0usize;

    for (idx, &(handle, win_bounds)) in targets.iter().take(MAX_AX_WINDOWS).enumerate() {
        if cancel.load(Ordering::Relaxed)
            || Instant::now() >= deadline
            || total_collected >= MAX_TOTAL_ELEMENTS
        {
            break;
        }
        let Some(&pid) = pid_by_handle.get(&handle) else {
            continue;
        };

        let app = unsafe { AXUIElementCreateApplication(pid as i32) };
        if app.is_null() {
            continue;
        }
        let windows = unsafe { copy_attr(app, kAXWindowsAttribute) };
        if windows.is_null() {
            unsafe { CFRelease(app) };
            continue;
        }

        let mut matched: Option<AXUIElementRef> = None;
        let ax_windows = unsafe { array_items(windows) };
        for ax_win in ax_windows {
            if matched.is_some() {
                unsafe { CFRelease(ax_win) };
                continue;
            }
            let mut window_id: u32 = 0;
            let id_ok =
                unsafe { ax_window_id(ax_win, &mut window_id) } && window_id as isize == handle;
            let bounds_ok = !id_ok
                && unsafe { frame_of(ax_win) }
                    .map(|frame| frame_matches(frame, win_bounds))
                    .unwrap_or(false);
            if id_ok || bounds_ok {
                matched = Some(ax_win);
            } else {
                unsafe { CFRelease(ax_win) };
            }
        }
        unsafe { CFRelease(windows) };
        unsafe { CFRelease(app) };

        let Some(ax_win) = matched else {
            continue;
        };

        let remaining = MAX_TOTAL_ELEMENTS - total_collected;
        let budget = remaining.min(MAX_ELEMENTS_PER_WINDOW);
        let rects = unsafe { collect_bfs(ax_win, win_bounds, budget, deadline, cancel) };
        unsafe { CFRelease(ax_win) };
        total_collected += rects.len();
        results[idx] = rects;
    }

    results
}

unsafe fn copy_attr(element: AXUIElementRef, attribute: CFStringRef) -> CFTypeRef {
    let mut value: CFTypeRef = ptr::null();
    if unsafe { AXUIElementCopyAttributeValue(element, attribute, &mut value) } == 0
        && !value.is_null()
    {
        value
    } else {
        ptr::null()
    }
}

unsafe fn array_items(value: CFTypeRef) -> Vec<CFTypeRef> {
    let mut out = Vec::new();
    if unsafe { CFGetTypeID(value) != CFArrayGetTypeID() } {
        return out;
    }
    let array = value as CFArrayRef;
    let count = unsafe { CFArrayGetCount(array) };
    for i in 0..count {
        let item = unsafe { CFArrayGetValueAtIndex(array, i) };
        if !item.is_null() {
            out.push(unsafe { CFRetain(item) });
        }
    }
    out
}

unsafe fn ax_window_id(element: AXUIElementRef, out: &mut u32) -> bool {
    let symbol = CString::new("_AXUIElementGetWindow").ok();
    let Some(symbol) = symbol else {
        return false;
    };
    let func = unsafe { dlsym(RTLD_DEFAULT, symbol.as_ptr()) };
    if func.is_null() {
        return false;
    }
    let func: unsafe extern "C" fn(AXUIElementRef, *mut u32) -> i32 =
        unsafe { std::mem::transmute(func) };
    unsafe { func(element, out) == 0 }
}

/// 返回 AX 元素的逻辑屏幕矩形 `(x, y, width, height)`。
unsafe fn frame_of(element: AXUIElementRef) -> Option<(f64, f64, f64, f64)> {
    let (pos_val, size_val) = unsafe {
        (
            copy_attr(element, kAXPositionAttribute),
            copy_attr(element, kAXSizeAttribute),
        )
    };
    if pos_val.is_null() || size_val.is_null() {
        if !pos_val.is_null() {
            unsafe { CFRelease(pos_val) };
        }
        if !size_val.is_null() {
            unsafe { CFRelease(size_val) };
        }
        return None;
    }
    let mut point = CGPoint { x: 0.0, y: 0.0 };
    let mut size = CGSize {
        width: 0.0,
        height: 0.0,
    };
    let pos_ok = unsafe {
        AXValueGetValue(
            pos_val as AXValueRef,
            AX_VALUE_CGPOINT_TYPE,
            (&mut point as *mut CGPoint).cast(),
        )
    };
    let size_ok = unsafe {
        AXValueGetValue(
            size_val as AXValueRef,
            AX_VALUE_CGSIZE_TYPE,
            (&mut size as *mut CGSize).cast(),
        )
    };
    unsafe {
        CFRelease(pos_val);
        CFRelease(size_val);
    }
    if pos_ok && size_ok && size.width > 0.0 && size.height > 0.0 {
        Some((point.x, point.y, size.width, size.height))
    } else {
        None
    }
}

fn frame_matches(frame: (f64, f64, f64, f64), bounds: PhysicalRect) -> bool {
    let (x, y, w, h) = frame;
    let (px, py) = display::point_to_physical(x, y);
    let (ex, ey) = display::point_to_physical(x + w, y + h);
    let left = px.round() as i32;
    let top = py.round() as i32;
    let width = (ex - px).round() as i32;
    let height = (ey - py).round() as i32;
    (left - bounds.x).abs() <= 6
        && (top - bounds.y).abs() <= 6
        && (width - bounds.width as i32).abs() <= 8
        && (height - bounds.height as i32).abs() <= 8
}

unsafe fn collect_bfs(
    root: AXUIElementRef,
    win_bounds: PhysicalRect,
    budget: usize,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Vec<PhysicalRect> {
    let mut out = Vec::with_capacity(64);
    let mut queue: VecDeque<(AXUIElementRef, PhysicalRect, u8)> = VecDeque::with_capacity(64);
    let root_retained = unsafe { CFRetain(root) };
    queue.push_back((root_retained, win_bounds, 0));

    while let Some((node, parent_rect, depth)) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline || out.len() >= budget {
            unsafe { CFRelease(node) };
            break;
        }
        if depth >= MAX_AX_DEPTH {
            unsafe { CFRelease(node) };
            continue;
        }

        let children = unsafe {
            let value = copy_attr(node, kAXChildrenAttribute);
            if value.is_null() {
                Vec::new()
            } else {
                let items = array_items(value);
                CFRelease(value);
                items
            }
        };
        unsafe { CFRelease(node) };

        for child in children {
            if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline || out.len() >= budget {
                unsafe { CFRelease(child) };
                continue;
            }
            let mut child_rect = parent_rect;
            let mut should_descend = true;
            if let Some((x, y, w, h)) = unsafe { frame_of(child) } {
                let (px, py) = display::point_to_physical(x, y);
                let (ex, ey) = display::point_to_physical(x + w, y + h);
                let left = (px.round() as i32).max(win_bounds.x);
                let top = (py.round() as i32).max(win_bounds.y);
                let right = (ex.round() as i32).min(win_bounds.right());
                let bottom = (ey.round() as i32).min(win_bounds.bottom());
                let cw = right - left;
                let ch = bottom - top;
                if cw >= 12 && ch >= 12 {
                    let rect = PhysicalRect::new(left, top, cw as u32, ch as u32);
                    child_rect = rect;
                    if rect != win_bounds && rect != parent_rect {
                        out.push(rect);
                    }
                    should_descend = cw >= 32 && ch >= 32;
                }
            }
            if should_descend {
                queue.push_back((child, child_rect, depth + 1));
            } else {
                unsafe { CFRelease(child) };
            }
        }
    }

    out
}
