//! macOS 显示器枚举实现（CoreGraphics，坐标统一为物理像素）。

use core_graphics::display::CGDisplay;
use core_graphics::event::CGEvent;
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use rustpin_core::{MonitorInfo, PhysicalRect};

use crate::error::PlatformError;

pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, PlatformError> {
    let ids = CGDisplay::active_displays()
        .map_err(|e| PlatformError::Native(format!("CGGetActiveDisplayList failed: {e}")))?;
    let main_id = CGDisplay::main().id;
    let mut monitors = Vec::with_capacity(ids.len());
    for id in ids {
        let display = CGDisplay::new(id);
        let bounds = display.bounds();
        let points_w = bounds.size.width;
        let points_h = bounds.size.height;
        let pixels_w = display.pixels_wide();
        let pixels_h = display.pixels_high();
        if points_w <= 0.0 || points_h <= 0.0 || pixels_w == 0 || pixels_h == 0 {
            continue;
        }
        let scale = (pixels_w as f64 / points_w).max(1.0);
        let physical_w = (points_w * scale).round().max(1.0) as u32;
        let physical_h = (points_h * scale).round().max(1.0) as u32;
        monitors.push(MonitorInfo {
            id: 0,
            name: format!("Display {id}"),
            bounds: PhysicalRect::new(
                (bounds.origin.x * scale).round() as i32,
                (bounds.origin.y * scale).round() as i32,
                physical_w,
                physical_h,
            ),
            dpi: (scale * 96.0).round() as u32,
            is_primary: id == main_id,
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
    let displays = match CGDisplay::active_displays() {
        Ok(ids) => ids,
        Err(_) => vec![CGDisplay::main().id],
    };
    for id in displays {
        let display = CGDisplay::new(id);
        let bounds = display.bounds();
        if x >= bounds.origin.x
            && x < bounds.origin.x + bounds.size.width
            && y >= bounds.origin.y
            && y < bounds.origin.y + bounds.size.height
        {
            let scale_x = if bounds.size.width > 0.0 {
                display.pixels_wide() as f64 / bounds.size.width
            } else {
                1.0
            };
            let scale_y = if bounds.size.height > 0.0 {
                display.pixels_high() as f64 / bounds.size.height
            } else {
                1.0
            };
            return (x * scale_x, y * scale_y);
        }
    }
    let main = CGDisplay::main();
    let bounds = main.bounds();
    let scale_x = if bounds.size.width > 0.0 {
        main.pixels_wide() as f64 / bounds.size.width
    } else {
        1.0
    };
    let scale_y = if bounds.size.height > 0.0 {
        main.pixels_high() as f64 / bounds.size.height
    } else {
        1.0
    };
    (x * scale_x, y * scale_y)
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
