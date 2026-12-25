//! Windows 通用系统服务（数据目录、主题检测、开机自启、资源管理器定位与原子写入）。

use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::core::{w, HSTRING};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};

use crate::APP_IDENTITY;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = APP_IDENTITY;

/// 默认配置与数据根目录（`%APPDATA%\<APP_IDENTITY>`）。
pub fn default_app_data_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join(APP_IDENTITY);
    }
    PathBuf::from(format!("{APP_IDENTITY}Data"))
}

/// 默认系统图片目录（`%USERPROFILE%\Pictures`）。
pub fn default_pictures_dir() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")?;
    let pictures = PathBuf::from(profile).join("Pictures");
    pictures.is_dir().then_some(pictures)
}

/// 从注册表读取 Windows 应用默认深浅色偏好（`AppsUseLightTheme == 0` 表示深色）。
pub fn system_prefers_dark() -> bool {
    let mut value: u32 = 1;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_ok() && value == 0
}

/// 读取 Windows 当前用户的系统代理配置（`Internet Settings` 注册表项）。
/// 仅支持手动配置的 HTTP/HTTPS 代理；PAC 自动配置脚本不在此解析范围内。
pub fn system_proxy_url() -> Option<String> {
    let mut enabled: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings"),
            w!("ProxyEnable"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut enabled as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status.is_err() || enabled == 0 {
        return None;
    }

    let mut buffer = [0u16; 512];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings"),
            w!("ProxyServer"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1).min(buffer.len());
    parse_proxy_server(&String::from_utf16_lossy(&buffer[..len]))
}

fn parse_proxy_server(server: &str) -> Option<String> {
    let server = server.trim();
    let candidate = if server.contains('=') {
        let mut http = None;
        let mut https = None;
        for part in server.split(';') {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            match key.trim().to_ascii_lowercase().as_str() {
                "https" => https = Some(value),
                "http" => http = Some(value),
                _ => {}
            }
        }
        https.or(http)?
    } else {
        server
    };
    if candidate.is_empty() {
        return None;
    }
    Some(if candidate.contains("://") {
        candidate.to_string()
    } else {
        format!("http://{candidate}")
    })
}

/// 同步当前用户开机自启注册表项。
pub fn set_auto_start(enabled: bool) -> std::io::Result<()> {
    if enabled {
        let exe = std::env::current_exe()?;
        let exe_str = format!("\"{}\"", exe.display());
        let status = Command::new("reg")
            .args([
                "add",
                RUN_REG_KEY,
                "/v",
                RUN_VALUE_NAME,
                "/t",
                "REG_SZ",
                "/d",
                &exe_str,
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()?;
        if !status.success() {
            return Err(std::io::Error::other("reg add failed"));
        }
    } else {
        let _ = Command::new("reg")
            .args(["delete", RUN_REG_KEY, "/v", RUN_VALUE_NAME, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    Ok(())
}

/// 在 Windows 资源管理器中打开文件所在目录并选中目标文件。
pub fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        Command::new("explorer.exe").arg(path).spawn()?;
    } else {
        let arg = format!("/select,{}", path.display());
        Command::new("explorer.exe").arg(arg).spawn()?;
    }
    Ok(())
}

/// 先写入同目录临时文件并 `sync_all`，再通过 `MoveFileExW` 原子替换目标文件。
pub fn atomic_write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("tmp.{}", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        let from = HSTRING::from(temp.as_os_str());
        let to = HSTRING::from(path.as_os_str());
        unsafe {
            MoveFileExW(
                &from,
                &to,
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(std::io::Error::from)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

/// 调用 `DwmFlush` 等待 DWM 完成当前帧合成，确保隐藏浮层后再抓屏无残影。
pub fn wait_compositor_frame() {
    let _ = unsafe { DwmFlush() };
}

/// 计算当前系统本地时间相对 UTC 的秒数偏移（例如东八区返回 `+28800`）。
pub fn local_time_offset_secs() -> i64 {
    use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    let local = unsafe { GetLocalTime() };
    let utc = unsafe { GetSystemTime() };
    let local_s = systemtime_to_pseudo_secs(&local);
    let utc_s = systemtime_to_pseudo_secs(&utc);
    // 按分钟取整避免两次调用恰巧跨秒产生 ±1s 抖动。
    ((local_s - utc_s) as f64 / 60.0).round() as i64 * 60
}

fn systemtime_to_pseudo_secs(t: &windows::Win32::Foundation::SYSTEMTIME) -> i64 {
    let days = days_from_civil(i64::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay));
    days * 86_400 + i64::from(t.wHour) * 3_600 + i64::from(t.wMinute) * 60 + i64::from(t.wSecond)
}

/// Howard Hinnant 公历日期转 Unix epoch 天数。
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(m);
    let d = u64::from(d);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

#[cfg(test)]
mod tests {
    use super::parse_proxy_server;

    #[test]
    fn parses_system_proxy_variants() {
        assert_eq!(
            parse_proxy_server("127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            parse_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7891;ftp=127.0.0.1:21")
                .as_deref(),
            Some("http://127.0.0.1:7891")
        );
        assert_eq!(parse_proxy_server("   "), None);
    }
}
