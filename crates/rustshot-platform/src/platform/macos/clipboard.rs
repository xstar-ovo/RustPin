//! macOS 剪贴板读写实现（基于 `arboard`，复用项目统一 BGRA 帧布局）。

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use arboard::{Clipboard, ImageData};
use rustshot_core::{CapturedFrame, PhysicalRect};

use crate::error::PlatformError;
use crate::traits::ClipboardContent;

pub fn write_image(frame: &CapturedFrame) -> Result<(), PlatformError> {
    let mut cb = Clipboard::new().map_err(|e| PlatformError::Clipboard(e.to_string()))?;
    let mut rgba = vec![0u8; frame.bgra.len()];
    for (s, d) in frame
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        *d = [s[2], s[1], s[0], s[3]];
    }
    cb.set_image(ImageData {
        width: frame.width() as usize,
        height: frame.height() as usize,
        bytes: Cow::Owned(rgba),
    })
    .map_err(|e| PlatformError::Clipboard(e.to_string()))?;
    LAST_CHANGE_COUNT.store(pasteboard_change_count(), Ordering::SeqCst);
    Ok(())
}

pub fn write_text(text: &str) -> Result<(), PlatformError> {
    let mut cb = Clipboard::new().map_err(|e| PlatformError::Clipboard(e.to_string()))?;
    cb.set_text(text.to_string())
        .map_err(|e| PlatformError::Clipboard(e.to_string()))?;
    LAST_CHANGE_COUNT.store(pasteboard_change_count(), Ordering::SeqCst);
    Ok(())
}

pub fn read_content() -> Result<Option<ClipboardContent>, PlatformError> {
    let mut cb = Clipboard::new().map_err(|e| PlatformError::Clipboard(e.to_string()))?;
    if let Ok(img) = cb.get_image() {
        let mut bgra = vec![0u8; img.bytes.len()];
        for (s, d) in img
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
        {
            *d = [s[2], s[1], s[0], s[3]];
        }
        let rect = PhysicalRect::new(0, 0, img.width as u32, img.height as u32);
        if let Ok(frame) = CapturedFrame::new(rect, bgra) {
            return Ok(Some(ClipboardContent::Image(frame)));
        }
    }
    if let Ok(text) = cb.get_text() {
        if !text.trim().is_empty() {
            return Ok(Some(ClipboardContent::Text(text)));
        }
    }
    Ok(None)
}

static LISTENING: AtomicBool = AtomicBool::new(false);
static LAST_CHANGE_COUNT: AtomicIsize = AtomicIsize::new(-1);

fn pasteboard_change_count() -> isize {
    objc2_app_kit::NSPasteboard::generalPasteboard().changeCount()
}

pub fn start_listener() -> Result<(), PlatformError> {
    LAST_CHANGE_COUNT.store(pasteboard_change_count(), Ordering::SeqCst);
    LISTENING.store(true, Ordering::SeqCst);
    Ok(())
}

pub fn stop_listener() {
    LISTENING.store(false, Ordering::SeqCst);
}

pub fn poll_changed() -> bool {
    if !LISTENING.load(Ordering::SeqCst) {
        return false;
    }
    let current = pasteboard_change_count();
    let last = LAST_CHANGE_COUNT.swap(current, Ordering::SeqCst);
    last != -1 && current != last
}
