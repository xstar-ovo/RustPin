use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::OnceLock;

use windows::core::{s, w, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HDC,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NOSOUND, NIIF_USER, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    GetSystemMetrics, LoadImageW, PostMessageW, SetForegroundWindow, TrackPopupMenu, HICON,
    ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, MF_POPUP, MF_SEPARATOR, MF_STRING, SM_CXSMICON,
    SM_CYSMICON, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_NULL, WM_USER,
};

use crate::error::PlatformError;
use crate::traits::{TrayHandle, TrayMenuState, WindowHandle};

use super::to_hwnd;

pub const WM_TRAY_ICON: u32 = WM_USER + 101;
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

pub struct TrayIcon {
    hwnd: HWND,
    id: u32,
    icon: HICON,
}

impl TrayHandle for TrayIcon {
    fn create(owner: WindowHandle, tooltip: &str) -> Result<Self, PlatformError> {
        let hwnd = to_hwnd(owner);
        let icon = create_app_icon()?;
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: icon,
            ..Default::default()
        };

        for (dst, src) in nid.szTip.iter_mut().zip(tooltip.encode_utf16()) {
            *dst = src;
        }

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
        if !ok {
            unsafe {
                let _ = DestroyIcon(icon);
            }
            return Err(PlatformError::Win32(windows::core::Error::from_win32()));
        }

        Ok(Self { hwnd, id: 1, icon })
    }

    fn update_tooltip(&self, tooltip: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        for (dst, src) in nid.szTip.iter_mut().zip(tooltip.encode_utf16()) {
            *dst = src;
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn show_notification(&self, title: &str, message: &str) -> bool {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_USER | NIIF_NOSOUND,
            hBalloonIcon: self.icon,
            ..Default::default()
        };
        let title_limit = nid.szInfoTitle.len() - 1;
        let message_limit = nid.szInfo.len() - 1;
        for (dst, src) in nid.szInfoTitle[..title_limit]
            .iter_mut()
            .zip(title.encode_utf16())
        {
            *dst = src;
        }
        for (dst, src) in nid.szInfo[..message_limit]
            .iter_mut()
            .zip(message.encode_utf16())
        {
            *dst = src;
        }
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() }
    }

    fn show_context_menu(owner: WindowHandle, state: &TrayMenuState<'_>) {
        let hwnd = to_hwnd(owner);
        apply_window_dark_mode(hwnd, state.dark);
        let capture_hotkey = state.capture_hotkey;
        let record_hotkey = state.record_hotkey;
        let toggle_pins_hotkey = state.toggle_pins_hotkey;
        let pins_hidden = state.pins_hidden;
        let available_update = state.available_update;
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };

            if let Some(tag) = available_update {
                if let Ok(update_menu) = CreatePopupMenu() {
                    let goto_label: Vec<u16> = "前往更新页面...\0".encode_utf16().collect();
                    let ignore_label: Vec<u16> = "暂不提醒此版本\0".encode_utf16().collect();
                    let disable_label: Vec<u16> = "关闭自动更新提醒\0".encode_utf16().collect();
                    let _ = AppendMenuW(
                        update_menu,
                        MF_STRING,
                        CMD_UPDATE,
                        PCWSTR(goto_label.as_ptr()),
                    );
                    let _ = AppendMenuW(update_menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(
                        update_menu,
                        MF_STRING,
                        CMD_IGNORE_UPDATE,
                        PCWSTR(ignore_label.as_ptr()),
                    );
                    let _ = AppendMenuW(
                        update_menu,
                        MF_STRING,
                        CMD_DISABLE_UPDATE_NOTIFY,
                        PCWSTR(disable_label.as_ptr()),
                    );
                    let sub_label: Vec<u16> = format!("● 新版本 {tag}\0").encode_utf16().collect();
                    let _ = AppendMenuW(
                        menu,
                        MF_POPUP,
                        update_menu.0 as usize,
                        PCWSTR(sub_label.as_ptr()),
                    );
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
            }

            // 托盘菜单仅展示主快捷键并用 `\t` 右对齐，避免附加快捷键或括号把菜单拉得过宽。
            let primary_capture = capture_hotkey
                .split(" / ")
                .next()
                .unwrap_or(capture_hotkey)
                .split(" (+")
                .next()
                .unwrap_or(capture_hotkey)
                .trim();
            let capture_label: Vec<u16> =
                if primary_capture.is_empty() || primary_capture == "未绑定" {
                    "截图\0".to_string()
                } else {
                    format!("截图\t{primary_capture}\0")
                }
                .encode_utf16()
                .collect();
            let fullscreen_label: Vec<u16> = "截取全屏\0".encode_utf16().collect();
            let record_label: Vec<u16> = match record_hotkey {
                Some(k) if !k.trim().is_empty() => format!("屏幕录制\t{k}\0"),
                _ => "屏幕录制\0".to_string(),
            }
            .encode_utf16()
            .collect();
            let demo_label: Vec<u16> = "演示画布\0".encode_utf16().collect();
            let editor_label: Vec<u16> = "图片编辑\0".encode_utf16().collect();
            let toggle_title = if pins_hidden {
                "显示贴图"
            } else {
                "隐藏贴图"
            };
            let toggle_label: Vec<u16> = match toggle_pins_hotkey {
                Some(k) if !k.trim().is_empty() => format!("{toggle_title}\t{k}\0"),
                _ => format!("{toggle_title}\0"),
            }
            .encode_utf16()
            .collect();
            let history_label: Vec<u16> = "历史记录\0".encode_utf16().collect();
            let open_dir_label: Vec<u16> = "打开目录\0".encode_utf16().collect();
            let settings_label: Vec<u16> = if available_update.is_some() {
                "设置中心 ●\0"
            } else {
                "设置中心\0"
            }
            .encode_utf16()
            .collect();
            let exit_label: Vec<u16> = "退出\0".encode_utf16().collect();

            let _ = AppendMenuW(menu, MF_STRING, CMD_CAPTURE, PCWSTR(capture_label.as_ptr()));
            if let Ok(delay_menu) = CreatePopupMenu() {
                for (index, seconds) in CAPTURE_DELAY_SECONDS.iter().enumerate() {
                    let label = HSTRING::from(format!("{seconds} 秒"));
                    let _ = AppendMenuW(
                        delay_menu,
                        MF_STRING,
                        CMD_DELAYED_CAPTURE_BASE + index,
                        &label,
                    );
                }
                if AppendMenuW(menu, MF_POPUP, delay_menu.0 as usize, w!("延迟截图")).is_err() {
                    let _ = DestroyMenu(delay_menu);
                }
            }
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_FULLSCREEN_CAPTURE,
                PCWSTR(fullscreen_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_RECORD_SCREEN,
                PCWSTR(record_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_DEMO_CANVAS,
                PCWSTR(demo_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_IMAGE_EDITOR,
                PCWSTR(editor_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_TOGGLE_PINS,
                PCWSTR(toggle_label.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_HISTORY, PCWSTR(history_label.as_ptr()));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_SAVE_DIR,
                PCWSTR(open_dir_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_SETTINGS,
                PCWSTR(settings_label.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit_label.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);

            // Win32 规范要求先置前再弹出菜单，并在结束后投递 WM_NULL，否则点击菜单外区域无法自动关闭。
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                hwnd,
                None,
            );
            let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }
}

type FnAllowDarkModeForWindow = unsafe extern "system" fn(HWND, i32) -> i32;
type FnSetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
type FnFlushMenuThemes = unsafe extern "system" fn();

const UXTHEME_ORDINAL_ALLOW_DARK_MODE_FOR_WINDOW: usize = 133;
const UXTHEME_ORDINAL_SET_PREFERRED_APP_MODE: usize = 135;
const UXTHEME_ORDINAL_FLUSH_MENU_THEMES: usize = 136;
const PREFERRED_APP_MODE_FORCE_DARK: i32 = 2;
const PREFERRED_APP_MODE_FORCE_LIGHT: i32 = 3;
// uxtheme 的 PreferredAppMode 枚举实际为 Auto(i32)，Default 行为对应 "4"。
const PREFERRED_APP_MODE_DEFAULT: i32 = 4;

struct DarkMenuApi {
    allow_dark_mode_for_window: Option<FnAllowDarkModeForWindow>,
    set_preferred_app_mode: FnSetPreferredAppMode,
    flush_menu_themes: FnFlushMenuThemes,
}

/// 仅在 Windows 10 1903（Build 18362）及以上解析 uxtheme 序数导出，避免旧系统误调其他函数。
fn supports_dark_menus(major: u32, build: u32) -> bool {
    major > 10 || (major == 10 && build >= 18362)
}

fn windows_version() -> Option<(u32, u32)> {
    #[repr(C)]
    struct RtlOsVersionInfoW {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform_id: u32,
        csd_version: [u16; 128],
    }
    type FnRtlGetVersion = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;
    // SAFETY: ntdll 为已加载系统模块；RtlGetVersion 导出地址非空且符合该签名；info 为尺寸已初始化、可写的兼容结构体。
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        let proc = GetProcAddress(ntdll, s!("RtlGetVersion"))?;
        let rtl_get_version: FnRtlGetVersion = std::mem::transmute(proc);
        let mut info = RtlOsVersionInfoW {
            size: size_of::<RtlOsVersionInfoW>() as u32,
            major: 0,
            minor: 0,
            build: 0,
            platform_id: 0,
            csd_version: [0; 128],
        };
        (rtl_get_version(&mut info) == 0).then_some((info.major, info.build))
    }
}

fn dark_menu_api() -> Option<&'static DarkMenuApi> {
    static API: OnceLock<Option<DarkMenuApi>> = OnceLock::new();
    API.get_or_init(|| {
        let (major, build) = windows_version()?;
        if !supports_dark_menus(major, build) {
            return None;
        }
        // 进程生命周期内复用 uxtheme 模块与函数指针，避免重复加载/解析。
        let uxtheme = unsafe {
            // SAFETY: uxtheme.dll 为 Windows 系统模块；句柄有意不卸载，供进程生命周期内复用。
            LoadLibraryW(w!("uxtheme.dll"))
        }
        .ok()?;
        // SAFETY: supports_dark_menus 已保证 Windows >= 10 1903（Build 18362），该版本起序数
        // 133/135/136 分别对应上述导出；仅在 GetProcAddress 返回非空地址后 transmute，
        // 函数签名与 extern "system" ABI 兼容（AllowDarkModeForWindow 的 bool 参数按 32 位寄存器传值，返回值忽略）。
        let (allow, set_mode, flush) = unsafe {
            let allow = GetProcAddress(
                uxtheme,
                PCSTR(UXTHEME_ORDINAL_ALLOW_DARK_MODE_FOR_WINDOW as *const u8),
            )
            .map(|p| std::mem::transmute::<_, FnAllowDarkModeForWindow>(p));
            let set_mode = GetProcAddress(
                uxtheme,
                PCSTR(UXTHEME_ORDINAL_SET_PREFERRED_APP_MODE as *const u8),
            )
            .map(|p| std::mem::transmute::<_, FnSetPreferredAppMode>(p))?;
            let flush = GetProcAddress(
                uxtheme,
                PCSTR(UXTHEME_ORDINAL_FLUSH_MENU_THEMES as *const u8),
            )
            .map(|p| std::mem::transmute::<_, FnFlushMenuThemes>(p))?;
            (allow, set_mode, flush)
        };
        Some(DarkMenuApi {
            allow_dark_mode_for_window: allow,
            set_preferred_app_mode: set_mode,
            flush_menu_themes: flush,
        })
    })
    .as_ref()
}

/// 标记托盘窗口允许深色原生控件。
fn apply_window_dark_mode(hwnd: HWND, dark: bool) {
    let Some(api) = dark_menu_api() else {
        return;
    };
    let Some(allow) = api.allow_dark_mode_for_window else {
        return;
    };
    // SAFETY: hwnd 为当前托盘窗口的有效句柄；allow 来自已通过版本门控的 uxtheme 导出。
    unsafe {
        let _ = allow(hwnd, i32::from(dark));
    }
}

/// 将应用主题同步到 uxtheme 进程级偏好：`None` 跟随系统，`Some(true)` 深色，`Some(false)` 浅色。
fn preferred_app_mode(dark: Option<bool>) -> i32 {
    match dark {
        None => PREFERRED_APP_MODE_DEFAULT,
        Some(true) => PREFERRED_APP_MODE_FORCE_DARK,
        Some(false) => PREFERRED_APP_MODE_FORCE_LIGHT,
    }
}

pub(super) fn apply_native_theme(dark: Option<bool>) {
    let Some(api) = dark_menu_api() else {
        return;
    };
    let mode = preferred_app_mode(dark);
    // SAFETY: 函数指针已通过版本门控与空值检查；mode 为 uxtheme 定义的枚举值，调用签名匹配 extern "system"。
    unsafe {
        let _ = (api.set_preferred_app_mode)(mode);
        (api.flush_menu_themes)();
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyIcon(self.icon);
        }
    }
}

/// 优先从可执行文件内嵌资源（ID=1）按当前系统托盘 DPI 尺寸加载图标；
/// 若资源缺失（例如单元测试环境）则无缝回退至程序化绘制的 32x32 图标。
fn create_app_icon() -> Result<HICON, PlatformError> {
    if let Some(icon) = load_embedded_tray_icon() {
        return Ok(icon);
    }
    create_fallback_icon()
}

fn load_embedded_tray_icon() -> Option<HICON> {
    const APP_ICON_RES_ID: usize = 1;
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let handle = LoadImageW(
            Some(&hinst),
            PCWSTR(APP_ICON_RES_ID as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        if handle.is_invalid() {
            return None;
        }
        Some(HICON(handle.0))
    }
}

/// 程序化绘制 32x32 ARGB 兜底托盘图标。
fn create_fallback_icon() -> Result<HICON, PlatformError> {
    const SIZE: i32 = 32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let mut bits = null_mut();
        let color_bmp = CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (SIZE * SIZE * 4) as usize);
        render_tray_emblem(pixels, SIZE as usize);

        let mask_bmp = CreateBitmap(SIZE, SIZE, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info);
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask_bmp);
        Ok(icon?)
    }
}

fn render_tray_emblem(bgra: &mut [u8], size: usize) {
    let c = (size as f32 - 1.0) * 0.5;
    let half = size as f32 * 0.44;
    let radius = 6.0f32;

    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - c).abs();
            let dy = (y as f32 - c).abs();
            let qx = (dx - (half - radius)).max(0.0);
            let qy = (dy - (half - radius)).max(0.0);
            let dist = (qx * qx + qy * qy).sqrt() - radius;

            let idx = (y * size + x) * 4;
            if dist > 0.5 {
                continue;
            }

            let alpha = ((0.5 - dist).clamp(0.0, 1.0) * 255.0) as u8;
            let in_crosshair = (dx <= 1.2 && (3.2..=9.0).contains(&dy))
                || (dy <= 1.2 && (3.2..=9.0).contains(&dx))
                || (dx * dx + dy * dy <= 2.3 * 2.3);

            let (r, g, b) = if in_crosshair {
                (255u8, 255u8, 255u8)
            } else {
                (0x1Au8, 0x9Bu8, 0xFFu8)
            };

            bgra[idx] = b;
            bgra[idx + 1] = g;
            bgra[idx + 2] = r;
            bgra[idx + 3] = alpha;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{preferred_app_mode, supports_dark_menus};

    #[test]
    fn dark_menus_require_windows_10_1903() {
        assert!(!supports_dark_menus(10, 17763));
        assert!(supports_dark_menus(10, 18362));
        assert!(supports_dark_menus(10, 22000));
        assert!(supports_dark_menus(11, 0));
    }

    #[test]
    fn system_theme_maps_to_uxtheme_default_mode() {
        assert_eq!(preferred_app_mode(None), 4);
        assert_eq!(preferred_app_mode(Some(true)), 2);
        assert_eq!(preferred_app_mode(Some(false)), 3);
    }
}
