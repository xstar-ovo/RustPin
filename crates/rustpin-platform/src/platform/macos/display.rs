//! macOS 显示器枚举实现（CoreGraphics，坐标统一为物理像素）。

use core_graphics::display::CGDisplay;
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
