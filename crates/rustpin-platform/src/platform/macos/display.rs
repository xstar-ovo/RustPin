//! macOS 显示器枚举实现（CoreGraphics，坐标统一为物理像素）。

use core_graphics::display::CGDisplay;
use core_graphics::event::CGEvent;
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use rustpin_core::{
    display_index_at, layout_displays, map_display_point, DisplayGeometry, MonitorInfo,
};

use crate::error::PlatformError;

fn raw_displays() -> Vec<(u32, DisplayGeometry)> {
    let ids = CGDisplay::active_displays().unwrap_or_else(|_| vec![CGDisplay::main().id]);
    let main_id = CGDisplay::main().id;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let display = CGDisplay::new(id);
        let bounds = display.bounds();
        let point_width = bounds.size.width;
        let point_height = bounds.size.height;
        let pixel_width = display.pixels_wide();
        let pixel_height = display.pixels_high();
        if point_width <= 0.0 || point_height <= 0.0 || pixel_width == 0 || pixel_height == 0 {
            continue;
        }
        out.push((
            id,
            DisplayGeometry {
                point_x: bounds.origin.x,
                point_y: bounds.origin.y,
                point_width,
                point_height,
                pixel_width: pixel_width as u32,
                pixel_height: pixel_height as u32,
                is_primary: id == main_id,
            },
        ));
    }
    out
}

pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, PlatformError> {
    let raw = raw_displays();
    let geoms: Vec<DisplayGeometry> = raw.iter().map(|(_, g)| *g).collect();
    let bounds = layout_displays(&geoms);
    let mut monitors = Vec::with_capacity(raw.len());
    for ((id, geom), physical) in raw.iter().zip(bounds) {
        let scale = (geom.pixel_width as f64 / geom.point_width.max(1.0)).max(1.0);
        monitors.push(MonitorInfo {
            id: 0,
            name: format!("Display {id}"),
            bounds: physical,
            dpi: (scale * 96.0).round() as u32,
            is_primary: geom.is_primary,
        });
    }
    monitors.sort_by_key(|m| (!m.is_primary, m.bounds.x, m.bounds.y));
    for (idx, monitor) in monitors.iter_mut().enumerate() {
        monitor.id = idx;
    }
    Ok(monitors)
}

/// 将 CoreGraphics 全局逻辑坐标换算为与 `enumerate_monitors` 一致的物理像素坐标。
pub fn point_to_physical(x: f64, y: f64) -> (f64, f64) {
    let raw = raw_displays();
    let geoms: Vec<DisplayGeometry> = raw.iter().map(|(_, g)| *g).collect();
    let bounds = layout_displays(&geoms);
    if let Some(idx) = display_index_at(&geoms, x, y) {
        return map_display_point(&geoms[idx], bounds[idx], x, y);
    }
    if let Some(idx) = geoms.iter().position(|d| d.is_primary) {
        return map_display_point(&geoms[idx], bounds[idx], x, y);
    }
    (x, y)
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceKeyState(state: i32, keycode: u16) -> bool;
}

/// 返回当前鼠标位置的全局物理像素坐标（与 `enumerate_monitors` 的物理坐标系一致）。

/// 查询当前全局按键是否按下（HID 系统状态，用于非 Windows 的 Esc 兜底）。
pub fn is_key_down(keycode: u16) -> bool {
    unsafe { CGEventSourceKeyState(1, keycode) }
}

pub fn cursor_position() -> (i32, i32) {
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return (0, 0);
    };
    let Ok(event) = CGEvent::new(source) else {
        return (0, 0);
    };
    let point = event.location();
    let (x, y) = point_to_physical(point.x, point.y);
    (x.round() as i32, y.round() as i32)
}

static CURSOR_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 全局隐藏/恢复系统鼠标指针；按状态幂等配对，避免 hide/unhide 计数失衡。
pub fn set_system_cursor_hidden(hidden: bool) {
    use std::sync::atomic::Ordering;
    if CURSOR_HIDDEN.swap(hidden, Ordering::SeqCst) == hidden {
        return;
    }
    unsafe {
        if hidden {
            let _: () = objc2::msg_send![objc2::class!(NSCursor), hide];
        } else {
            let _: () = objc2::msg_send![objc2::class!(NSCursor), unhide];
        }
    }
}
