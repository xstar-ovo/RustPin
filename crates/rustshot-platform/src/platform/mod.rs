//! 按目标操作系统条件编译并导出唯一原生平台实现。
//!
//! 构建 Windows 包时，macOS 与 Linux 实现文件不会参与编译或链接，反之亦然。

use std::fs;
use std::path::Path;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use self::windows::{
    start_hotkey_capture, HotkeyCaptureEvent, HotkeyCaptureGuard,
    WindowsPlatform as NativePlatform, CAPTURE_DELAY_SECONDS, CMD_CAPTURE,
    CMD_DELAYED_CAPTURE_BASE, CMD_DEMO_CANVAS, CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT,
    CMD_FULLSCREEN_CAPTURE, CMD_HISTORY, CMD_IGNORE_UPDATE, CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR,
    CMD_PIN_CLIPBOARD, CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS,
    CMD_TOGGLE_PINS, CMD_UPDATE, WM_TRAY_ICON,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use self::macos::hotkey_capture::{start_hotkey_capture, HotkeyCaptureGuard};
#[cfg(target_os = "macos")]
pub use self::macos::{
    accessibility_preflight, configure_overlay_window, configure_passthrough_window,
    cursor_position, handle_second_instance, is_key_down, microphone_permission_state,
    open_privacy_settings, open_screen_capture_settings, poll_runtime_events,
    request_microphone_permission, screen_capture_preflight, screen_capture_request,
    set_system_cursor_hidden,
};
#[cfg(target_os = "macos")]
pub use self::macos::{
    MacosPlatform as NativePlatform, CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE,
    CMD_DEMO_CANVAS, CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY,
    CMD_IGNORE_UPDATE, CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD,
    CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS,
    CMD_UPDATE, WM_TRAY_ICON,
};

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod stub;
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub use self::stub::StubPlatform as NativePlatform;

/// 当前编译目标的原生平台单例。
pub const NATIVE_PLATFORM: NativePlatform = NativePlatform;

/// 原子写入：先写入同目录 `<文件名>.tmp.<pid>` 并 `sync_all`，再交给 `commit` 替换目标，
/// 失败时清理临时文件。临时文件命名与 `uninstall` 的残留清理规则保持一致。
pub(crate) fn write_atomic_with(
    path: &Path,
    data: &[u8],
    commit: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::io::Write;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target path has no file name",
        )
    })?;
    let mut temp_name = file_name.to_os_string();
    temp_name.push(format!(".tmp.{}", std::process::id()));
    let temp = path.with_file_name(temp_name);
    let result = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        commit(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_with_replaces_target_and_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!(
            "rustshot_atomic_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, b"old").unwrap();

        write_atomic_with(&path, b"new", |from, to| fs::rename(from, to)).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"new");
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("config.toml")]);
        fs::remove_dir_all(&dir).ok();
    }
}
