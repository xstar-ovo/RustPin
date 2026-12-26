//! macOS 快捷键录制：基于 NSEvent 本地按键监听，映射到项目统一的 Windows VK 表。

use std::ptr::NonNull;
use std::sync::Arc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};

use crate::{HotkeyCaptureEvent, MouseButtonKey};

pub struct HotkeyCaptureGuard {
    monitor: Option<Retained<AnyObject>>,
    _callback: Arc<dyn Fn(HotkeyCaptureEvent) + Send + Sync>,
}

unsafe impl Send for HotkeyCaptureGuard {}

impl HotkeyCaptureGuard {
    pub fn start(callback: impl Fn(HotkeyCaptureEvent) + Send + Sync + 'static) -> Self {
        let cb: Arc<dyn Fn(HotkeyCaptureEvent) + Send + Sync> = Arc::new(callback);
        let cb_for_block = Arc::clone(&cb);
        let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            let original = event;
            let event = unsafe { event.as_ref() };
            let kind = event.r#type();
            if kind == NSEventType::KeyDown {
                let flags = event.modifierFlags();
                let keycode = event.keyCode();
                let shift = flags.contains(NSEventModifierFlags::Shift);
                let ctrl = flags.contains(NSEventModifierFlags::Control);
                let alt = flags.contains(NSEventModifierFlags::Option);
                let meta = flags.contains(NSEventModifierFlags::Command);
                match keycode {
                    53 => cb_for_block(HotkeyCaptureEvent::Cancel),
                    51 if !ctrl && !alt && !shift && !meta => {
                        cb_for_block(HotkeyCaptureEvent::Clear)
                    }
                    _ => {
                        if let Some(vk) = macos_keycode_to_vk(keycode) {
                            cb_for_block(HotkeyCaptureEvent::Key {
                                vk,
                                ctrl,
                                alt,
                                shift,
                                meta,
                            });
                        }
                    }
                }
                return std::ptr::null_mut();
            }
            if kind == NSEventType::OtherMouseDown {
                let flags = event.modifierFlags();
                let button = event.buttonNumber();
                let mapped = match button {
                    2 => Some(MouseButtonKey::Middle),
                    3 => Some(MouseButtonKey::X1),
                    4 => Some(MouseButtonKey::X2),
                    n @ 5..=15 => Some(MouseButtonKey::Extra(n as u8 + 1)),
                    _ => None,
                };
                if let Some(button) = mapped {
                    cb_for_block(HotkeyCaptureEvent::Mouse {
                        button,
                        ctrl: flags.contains(NSEventModifierFlags::Control),
                        alt: flags.contains(NSEventModifierFlags::Option),
                        shift: flags.contains(NSEventModifierFlags::Shift),
                    });
                }
                return std::ptr::null_mut();
            }
            original.as_ptr()
        });
        let mask = NSEventMask::KeyDown | NSEventMask::OtherMouseDown;
        let monitor =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) };
        Self {
            monitor,
            _callback: cb,
        }
    }
}

impl Drop for HotkeyCaptureGuard {
    fn drop(&mut self) {
        if let Some(monitor) = self.monitor.take() {
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }
}

pub fn start_hotkey_capture(
    callback: impl Fn(HotkeyCaptureEvent) + Send + Sync + 'static,
) -> HotkeyCaptureGuard {
    HotkeyCaptureGuard::start(callback)
}

/// macOS 虚拟键码 (Carbon/AppKit keyCode) -> Windows VK 码，供现有组合键解析与展示复用。
pub fn macos_keycode_to_vk(keycode: u16) -> Option<u16> {
    Some(match keycode {
        // 字母区 ANSI
        0 => 0x41,
        1 => 0x53,
        2 => 0x44,
        3 => 0x46,
        4 => 0x48,
        5 => 0x47,
        6 => 0x5A,
        7 => 0x58,
        8 => 0x43,
        9 => 0x56,
        11 => 0x42,
        12 => 0x51,
        13 => 0x57,
        14 => 0x45,
        15 => 0x52,
        16 => 0x59,
        17 => 0x54,
        31 => 0x49,
        32 => 0x55,
        34 => 0x49,
        35 => 0x50,
        37 => 0x4C,
        38 => 0x4A,
        40 => 0x4B,
        45 => 0x4E,
        46 => 0x4D,
        // 数字区
        18 => 0x31,
        19 => 0x32,
        20 => 0x33,
        21 => 0x34,
        22 => 0x36,
        23 => 0x35,
        24 => 0xBB,
        25 => 0x39,
        26 => 0x37,
        27 => 0xBD,
        28 => 0x38,
        29 => 0x30,
        30 => 0xDD,
        33 => 0xDB,
        39 => 0xDE,
        41 => 0xBA,
        42 => 0xDC,
        43 => 0xBC,
        44 => 0xBF,
        47 => 0xBE,
        50 => 0xC0,
        // 功能键
        122 => 0x70,
        120 => 0x71,
        99 => 0x72,
        118 => 0x73,
        96 => 0x74,
        97 => 0x75,
        98 => 0x76,
        100 => 0x77,
        101 => 0x78,
        109 => 0x79,
        103 => 0x7A,
        111 => 0x7B,
        105 => 0x7C,
        107 => 0x7D,
        113 => 0x7E,
        106 => 0x7F,
        64 => 0x80,
        79 => 0x81,
        80 => 0x82,
        90 => 0x83,
        // 编辑与导航
        36 => 0x0D,
        48 => 0x09,
        49 => 0x20,
        51 => 0x08,
        117 => 0x2E,
        115 => 0x24,
        119 => 0x23,
        116 => 0x21,
        121 => 0x22,
        123 => 0x25,
        125 => 0x28,
        126 => 0x26,
        124 => 0x27,
        // 小键盘
        82 => 0x60,
        83 => 0x61,
        84 => 0x62,
        85 => 0x63,
        86 => 0x64,
        87 => 0x65,
        88 => 0x66,
        89 => 0x67,
        91 => 0x68,
        92 => 0x69,
        67 => 0x6A,
        69 => 0x6B,
        78 => 0x6D,
        65 => 0x6E,
        75 => 0x6F,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_keycodes_map_to_project_vks() {
        assert_eq!(macos_keycode_to_vk(0), Some(0x41)); // A
        assert_eq!(macos_keycode_to_vk(122), Some(0x70)); // F1
        assert_eq!(macos_keycode_to_vk(36), Some(0x0D)); // Return
        assert_eq!(macos_keycode_to_vk(44), Some(0xBF)); // Slash
        assert_eq!(macos_keycode_to_vk(123), Some(0x25)); // Left
        assert_eq!(macos_keycode_to_vk(53), None); // Esc is cancel, not a hotkey
    }

    #[test]
    fn cmd_modifier_produces_meta_hotkey() {
        let key = crate::format_hotkey_with_meta(false, false, false, true, 0x0D);
        assert_eq!(key.as_deref(), Some("Cmd+Enter"));
    }
}
