//! macOS 屏幕采集（ScreenCaptureKit `SCScreenshotManager`，macOS 14+）。
//!
//! 坐标统一为物理像素；多显示器按显示器物理边界裁剪拼接。

use std::ptr;
use std::slice;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

use block2::RcBlock;
use core_graphics::display::CGDisplay;
use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetBytesPerRow, CGBitmapContextGetData, CGColorSpace,
    CGContext, CGImage, CGImageAlphaInfo,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};
use rustshot_core::{layout_displays, CapturedFrame, DisplayGeometry, PhysicalRect};
use tracing::debug;

use crate::error::CaptureError;

const TIMEOUT: Duration = Duration::from_secs(5);
const PIXEL_FORMAT_BGRA: u32 = 0x4247_5241; // 'BGRA'

#[derive(Debug, Clone, Copy)]
struct MacDisplay {
    id: u32,
    bounds: PhysicalRect,
    pixel_w: u32,
    pixel_h: u32,
}

fn list_displays() -> Result<Vec<MacDisplay>, CaptureError> {
    let ids = CGDisplay::active_displays()
        .map_err(|e| CaptureError::Macos(format!("CGGetActiveDisplayList failed: {e}")))?;
    let main_id = CGDisplay::main().id;
    let mut raw = Vec::with_capacity(ids.len());
    for id in ids {
        let display = CGDisplay::new(id);
        let bounds = display.bounds();
        let point_width = bounds.size.width;
        let point_height = bounds.size.height;
        let pixel_w = display.pixels_wide();
        let pixel_h = display.pixels_high();
        if point_width <= 0.0 || point_height <= 0.0 || pixel_w == 0 || pixel_h == 0 {
            continue;
        }
        raw.push((
            id,
            DisplayGeometry {
                point_x: bounds.origin.x,
                point_y: bounds.origin.y,
                point_width,
                point_height,
                pixel_width: pixel_w as u32,
                pixel_height: pixel_h as u32,
                is_primary: id == main_id,
            },
        ));
    }
    let geoms: Vec<DisplayGeometry> = raw.iter().map(|(_, g)| *g).collect();
    let physical = layout_displays(&geoms);
    Ok(raw
        .into_iter()
        .zip(physical)
        .map(|((id, geom), bounds)| MacDisplay {
            id,
            bounds,
            pixel_w: geom.pixel_width,
            pixel_h: geom.pixel_height,
        })
        .collect())
}

fn error_string(err: &NSError) -> String {
    err.localizedDescription().to_string()
}

fn shareable_content() -> Result<Retained<SCShareableContent>, CaptureError> {
    let (tx, rx) = sync_channel::<Result<Retained<SCShareableContent>, String>>(1);
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let result = if !error.is_null() {
                Err(error_string(unsafe { &*error }))
            } else if content.is_null() {
                Err("ScreenCaptureKit returned no shareable content".to_string())
            } else {
                Ok(unsafe { Retained::retain(content) }
                    .expect("shareable content pointer was checked non-null"))
            };
            let _ = tx.send(result);
        },
    );
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    rx.recv_timeout(TIMEOUT)
        .map_err(|_| CaptureError::Macos("timed out waiting for shareable content".into()))?
        .map_err(CaptureError::Macos)
}

/// 将 CGImage 统一绘制到 RGBA8 位图上下文后转为项目使用的 BGRA 字节序。
fn cgimage_to_bgra(image: &CGImage) -> Result<(u32, u32, Vec<u8>), CaptureError> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    if width == 0 || height == 0 {
        return Err(CaptureError::Macos(
            "screenshot returned empty image".into(),
        ));
    }
    let color_space = CGColorSpace::new_device_rgb()
        .ok_or_else(|| CaptureError::Macos("failed to create RGB color space".into()))?;
    // kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big => 内存字节序 RGBA。
    let bitmap_info = CGImageAlphaInfo::PremultipliedLast.0 | (4 << 12);
    let ctx = unsafe {
        CGBitmapContextCreate(
            ptr::null_mut(),
            width,
            height,
            8,
            width * 4,
            Some(&color_space),
            bitmap_info,
        )
    }
    .ok_or_else(|| CaptureError::Macos("failed to create bitmap context".into()))?;
    let rect = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(width as f64, height as f64),
    );
    CGContext::draw_image(Some(&ctx), rect, Some(image));
    let data = CGBitmapContextGetData(Some(&ctx)) as *const u8;
    if data.is_null() {
        return Err(CaptureError::Macos("bitmap context has no data".into()));
    }
    let bytes_per_row = CGBitmapContextGetBytesPerRow(Some(&ctx));
    let src = unsafe { slice::from_raw_parts(data, bytes_per_row * height) };
    let mut bgra = vec![0u8; width * height * 4];
    for (row_idx, dst_row) in bgra.chunks_exact_mut(width * 4).enumerate() {
        let src_row = &src[row_idx * bytes_per_row..row_idx * bytes_per_row + width * 4];
        for (s, d) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0)
        {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
    }
    Ok((width as u32, height as u32, bgra))
}

fn capture_display(
    display_id: u32,
    pixel_w: u32,
    pixel_h: u32,
    exclude_self: bool,
) -> Result<Vec<u8>, CaptureError> {
    let content = shareable_content()?;
    let displays = unsafe { content.displays() };
    let display = displays
        .iter()
        .find(|d| unsafe { d.displayID() } == display_id)
        .ok_or_else(|| CaptureError::Macos(format!("display {display_id} not found")))?;
    let excluded = if exclude_self {
        let pid = std::process::id() as i32;
        let own_windows: Vec<Retained<SCWindow>> = unsafe { content.windows() }
            .to_vec()
            .into_iter()
            .filter(|window| {
                unsafe { window.owningApplication() }
                    .map(|app| unsafe { app.processID() } == pid)
                    .unwrap_or(false)
            })
            .collect();
        NSArray::from_retained_slice(&own_windows)
    } else {
        NSArray::<SCWindow>::new()
    };
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &excluded,
        )
    };
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(pixel_w as usize);
        config.setHeight(pixel_h as usize);
        config.setPixelFormat(PIXEL_FORMAT_BGRA);
        config.setScalesToFit(false);
        config.setShowsCursor(false);
    }
    let (tx, rx) = sync_channel::<Result<(u32, u32, Vec<u8>), String>>(1);
    let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        let result = if !error.is_null() {
            Err(error_string(unsafe { &*error }))
        } else if image.is_null() {
            Err("screenshot returned no image".to_string())
        } else {
            cgimage_to_bgra(unsafe { &*image }).map_err(|e| e.to_string())
        };
        let _ = tx.send(result);
    });
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&handler),
        );
    }
    let (width, height, bgra) = rx
        .recv_timeout(TIMEOUT)
        .map_err(|_| CaptureError::Macos("timed out waiting for screenshot".into()))?
        .map_err(CaptureError::Macos)?;
    if width != pixel_w || height != pixel_h {
        debug!("macOS screenshot size {width}x{height} differs from requested {pixel_w}x{pixel_h}");
    }
    Ok(bgra)
}

fn intersect(a: PhysicalRect, b: PhysicalRect) -> Option<PhysicalRect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(PhysicalRect::new(
        x0,
        y0,
        (x1 - x0) as u32,
        (y1 - y0) as u32,
    ))
}

/// 采集 `target` 覆盖的所有显示器并裁剪拼接进 BGRA 缓冲区。
fn capture_into_buffer(
    target: PhysicalRect,
    dst: &mut Vec<u8>,
    exclude_self: bool,
) -> Result<(), CaptureError> {
    let needed = (target.width as usize)
        .checked_mul(target.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(CaptureError::InvalidRegion)?;
    dst.resize(needed, 0);
    dst.fill(0);
    let displays = list_displays()?;
    let mut captured_any = false;
    for display in displays {
        let Some(inter) = intersect(display.bounds, target) else {
            continue;
        };
        captured_any = true;
        let src = capture_display(display.id, display.pixel_w, display.pixel_h, exclude_self)?;
        let src_w = display.pixel_w as usize;
        let src_h = display.pixel_h as usize;
        if src.len() != src_w * src_h * 4 {
            return Err(CaptureError::Macos(format!(
                "display {} returned {} bytes, expected {}",
                display.id,
                src.len(),
                src_w * src_h * 4
            )));
        }
        // 物理边界与像素尺寸可能因取整差 1px，按比例映射裁剪范围。
        let scale_x = src_w as f64 / display.bounds.width.max(1) as f64;
        let scale_y = src_h as f64 / display.bounds.height.max(1) as f64;
        let rel_x = ((inter.x - display.bounds.x) as f64 * scale_x)
            .round()
            .max(0.0) as usize;
        let rel_y = ((inter.y - display.bounds.y) as f64 * scale_y)
            .round()
            .max(0.0) as usize;
        let copy_w =
            (((inter.width as f64) * scale_x).round() as usize).min(src_w.saturating_sub(rel_x));
        let copy_h =
            (((inter.height as f64) * scale_y).round() as usize).min(src_h.saturating_sub(rel_y));
        if copy_w == 0 || copy_h == 0 {
            continue;
        }
        let dst_w = target.width as usize;
        let dst_h = target.height as usize;
        let dst_x = (inter.x - target.x).max(0) as usize;
        let dst_y = (inter.y - target.y).max(0) as usize;
        let copy_w = copy_w.min(dst_w.saturating_sub(dst_x));
        let copy_h = copy_h.min(dst_h.saturating_sub(dst_y));
        for row in 0..copy_h {
            let src_start = ((rel_y + row) * src_w + rel_x) * 4;
            let dst_start = ((dst_y + row) * dst_w + dst_x) * 4;
            let len = copy_w * 4;
            dst[dst_start..dst_start + len].copy_from_slice(&src[src_start..src_start + len]);
        }
    }
    if !captured_any {
        return Err(CaptureError::NoMonitors);
    }
    Ok(())
}

pub fn capture_region(bounds: PhysicalRect) -> Result<CapturedFrame, CaptureError> {
    capture_region_with_options(bounds, false)
}

pub fn capture_region_excluding_self(bounds: PhysicalRect) -> Result<CapturedFrame, CaptureError> {
    capture_region_with_options(bounds, true)
}

fn capture_region_with_options(
    bounds: PhysicalRect,
    exclude_self: bool,
) -> Result<CapturedFrame, CaptureError> {
    if bounds.width == 0 || bounds.height == 0 {
        return Err(CaptureError::InvalidRegion);
    }
    let mut bgra = Vec::new();
    capture_into_buffer(bounds, &mut bgra, exclude_self)?;
    Ok(CapturedFrame { bounds, bgra })
}

pub struct MacosRecorder {
    bounds: PhysicalRect,
    displays: Vec<MacDisplay>,
}

impl MacosRecorder {
    pub fn new(bounds: PhysicalRect) -> Result<Self, CaptureError> {
        if bounds.width == 0 || bounds.height == 0 {
            return Err(CaptureError::InvalidRegion);
        }
        let displays: Vec<MacDisplay> = list_displays()?
            .into_iter()
            .filter(|d| intersect(d.bounds, bounds).is_some())
            .collect();
        if displays.is_empty() {
            return Err(CaptureError::NoMonitors);
        }
        Ok(Self { bounds, displays })
    }

    pub fn count(&self) -> usize {
        self.displays.len().max(1)
    }

    pub fn capture_into(
        &mut self,
        dst: &mut CapturedFrame,
        _draw_cursor: bool,
    ) -> Result<bool, CaptureError> {
        let needed = (self.bounds.width as usize)
            .checked_mul(self.bounds.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(CaptureError::InvalidRegion)?;
        if dst.bounds != self.bounds || dst.bgra.len() != needed {
            *dst = CapturedFrame {
                bounds: self.bounds,
                bgra: vec![0u8; needed],
            };
        }
        let displays = self.displays.clone();
        let mut captured_any = false;
        dst.bgra.fill(0);
        for display in displays {
            let Some(inter) = intersect(display.bounds, self.bounds) else {
                continue;
            };
            captured_any = true;
            let src = capture_display(display.id, display.pixel_w, display.pixel_h, false)?;
            let src_w = display.pixel_w as usize;
            let src_h = display.pixel_h as usize;
            let dst_w = self.bounds.width as usize;
            let dst_h = self.bounds.height as usize;
            let scale_x = src_w as f64 / display.bounds.width.max(1) as f64;
            let scale_y = src_h as f64 / display.bounds.height.max(1) as f64;
            let rel_x = ((inter.x - display.bounds.x) as f64 * scale_x)
                .round()
                .max(0.0) as usize;
            let rel_y = ((inter.y - display.bounds.y) as f64 * scale_y)
                .round()
                .max(0.0) as usize;
            let copy_w = (((inter.width as f64) * scale_x).round() as usize)
                .min(src_w.saturating_sub(rel_x))
                .min(dst_w.saturating_sub((inter.x - self.bounds.x).max(0) as usize));
            let copy_h = (((inter.height as f64) * scale_y).round() as usize)
                .min(src_h.saturating_sub(rel_y))
                .min(dst_h.saturating_sub((inter.y - self.bounds.y).max(0) as usize));
            let dst_x = (inter.x - self.bounds.x).max(0) as usize;
            let dst_y = (inter.y - self.bounds.y).max(0) as usize;
            for row in 0..copy_h {
                let src_start = ((rel_y + row) * src_w + rel_x) * 4;
                let dst_start = ((dst_y + row) * dst_w + dst_x) * 4;
                let len = copy_w * 4;
                dst.bgra[dst_start..dst_start + len]
                    .copy_from_slice(&src[src_start..src_start + len]);
            }
        }
        if !captured_any {
            return Err(CaptureError::NoMonitors);
        }
        Ok(true)
    }
}
