//! macOS 顶部菜单栏托盘实现（基于 `tray-icon` + `muda`）。
//!
//! 主线程以 Slint 定时器轮询 `TrayIconEvent::receiver()` / `MenuEvent::receiver()`，
//! 通过平台门面 `poll_runtime_events()` 转为统一的 `RuntimeEvent`。

use std::cell::RefCell;
use std::rc::Rc;

use tracing::warn;
use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::error::PlatformError;
use crate::traits::{TrayHandle, TrayMenuState, WindowHandle};

pub const WM_TRAY_ICON: u32 = 0;
pub const CMD_CAPTURE: usize = 1001;
pub const CMD_EXIT: usize = 1002;
pub const CMD_PIN_CLIPBOARD: usize = 1003;
pub const CMD_RESTORE_PIN: usize = 1004;
pub const CMD_HISTORY: usize = 1006;
pub const CMD_SETTINGS: usize = 1007;
pub const CMD_TOGGLE_PINS: usize = 1008;
pub const CMD_UPDATE: usize = 1009;
pub const CMD_IGNORE_UPDATE: usize = 1010;
pub const CMD_DISABLE_UPDATE_NOTIFY: usize = 1011;
pub const CMD_DELAYED_CAPTURE_BASE: usize = 1012;
pub const CAPTURE_DELAY_SECONDS: [u32; 3] = [3, 5, 10];
pub const CMD_FULLSCREEN_CAPTURE: usize = 1015;
pub const CMD_RECORD_SCREEN: usize = 1016;
pub const CMD_DEMO_CANVAS: usize = 1017;
pub const CMD_IMAGE_EDITOR: usize = 1018;
pub const CMD_OPEN_SAVE_DIR: usize = 1019;
pub const CMD_RECENT_COLOR_BASE: usize = 1100;

const ICON_PNG: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/icon.png"
));

thread_local! {
    /// show_context_menu 无自参数，由主线程保存唯一的托盘实例以供弹出菜单。
    static CURRENT_TRAY: RefCell<Option<Rc<TrayIcon>>> = const { RefCell::new(None) };
}

pub struct MacosTray {
    inner: Rc<TrayIcon>,
}

fn decode_icon() -> Option<Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(ICON_PNG));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let out = reader.next_frame(&mut buf).ok()?;
    if out.color_type != png::ColorType::Rgba {
        return None;
    }
    buf.truncate(out.buffer_size());
    // 256px @ scale 16 = 16pt：菜单栏/视网膜屏都保持清晰。
    Icon::from_rgba_with_scale(buf, out.width, out.height, 16.0).ok()
}

impl TrayHandle for MacosTray {
    fn create(_owner: WindowHandle, tooltip: &str) -> Result<Self, PlatformError> {
        let mut builder = TrayIconBuilder::new()
            .with_tooltip(tooltip)
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(false);
        if let Some(icon) = decode_icon() {
            builder = builder.with_icon(icon);
        } else {
            warn!("failed to decode macOS tray icon, using empty icon");
        }
        let icon = builder
            .build()
            .map_err(|e| PlatformError::Native(e.to_string()))?;
        let inner = Rc::new(icon);
        CURRENT_TRAY.with(|slot| *slot.borrow_mut() = Some(inner.clone()));
        Ok(Self { inner })
    }

    fn update_tooltip(&self, tooltip: &str) {
        let _ = self.inner.set_tooltip(Some(tooltip));
    }

    fn show_notification(&self, title: &str, message: &str) -> bool {
        let escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            escape(message),
            escape(title)
        );
        std::process::Command::new("osascript")
            .args(["-e", &script])
            .spawn()
            .is_ok()
    }

    fn show_context_menu(_owner: WindowHandle, state: &TrayMenuState<'_>) {
        let Some(tray) = CURRENT_TRAY.with(|slot| slot.borrow().clone()) else {
            return;
        };
        let menu = Menu::new();
        let add = |id: usize, label: String| {
            let item = MenuItem::with_id(id.to_string(), label, true, None);
            if let Err(err) = menu.append(&item) {
                warn!("append macOS tray item failed: {err}");
            }
        };
        if let Some(tag) = state.available_update {
            let sub = Submenu::new(format!("新版本 {tag}"), true);
            for (id, label) in [
                (CMD_UPDATE, format!("前往更新页面（v{tag}）")),
                (CMD_IGNORE_UPDATE, "暂不提醒此版本".to_string()),
                (CMD_DISABLE_UPDATE_NOTIFY, "关闭自动更新提醒".to_string()),
            ] {
                let item = MenuItem::with_id(id.to_string(), label, true, None);
                let _ = sub.append(&item);
            }
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&sub);
            let _ = menu.append(&PredefinedMenuItem::separator());
        }
        let primary = state
            .capture_hotkey
            .split(" / ")
            .next()
            .unwrap_or("")
            .split(" (+")
            .next()
            .unwrap_or("")
            .trim();
        let capture = if primary.is_empty() || primary == "未绑定" {
            "截图".to_string()
        } else {
            format!("截图\t{primary}")
        };
        add(CMD_CAPTURE, capture);

        let delayed = Submenu::new("延迟截图", true);
        for (idx, secs) in CAPTURE_DELAY_SECONDS.iter().enumerate() {
            let item = MenuItem::with_id(
                (CMD_DELAYED_CAPTURE_BASE + idx).to_string(),
                format!("{secs} 秒"),
                true,
                None,
            );
            let _ = delayed.append(&item);
        }
        let _ = menu.append(&delayed);
        add(CMD_FULLSCREEN_CAPTURE, "截取全屏".to_string());
        add(
            CMD_RECORD_SCREEN,
            hotkey_label("屏幕录制", state.record_hotkey),
        );
        add(CMD_DEMO_CANVAS, "演示画布".to_string());
        add(CMD_IMAGE_EDITOR, "图片编辑".to_string());
        add(
            CMD_TOGGLE_PINS,
            hotkey_label(
                if state.pins_hidden {
                    "显示贴图"
                } else {
                    "隐藏贴图"
                },
                state.toggle_pins_hotkey,
            ),
        );
        let _ = menu.append(&PredefinedMenuItem::separator());
        add(CMD_HISTORY, "历史记录".to_string());
        add(CMD_OPEN_SAVE_DIR, "打开目录".to_string());
        add(
            CMD_SETTINGS,
            if state.available_update.is_some() {
                "设置中心 ●".to_string()
            } else {
                "设置中心".to_string()
            },
        );
        let _ = menu.append(&PredefinedMenuItem::separator());
        add(CMD_EXIT, "退出".to_string());

        tray.set_menu(Some(Box::new(menu)));
        tray.show_menu();
    }
}

fn hotkey_label(base: &str, hotkey: Option<&str>) -> String {
    match hotkey.map(str::trim).filter(|s| !s.is_empty()) {
        Some(k) => format!("{base}\t{k}"),
        None => base.to_string(),
    }
}
