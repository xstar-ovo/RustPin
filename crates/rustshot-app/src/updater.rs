//! 在线更新：GitHub Releases 版本检测 + 应用内一键热更新（下载 → SHA-256 校验 → 原子替换 → 自动重启）。

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use rustshot_platform::APP_IDENTITY;

use crate::sha256::{parse_sha256_text, Sha256};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 热更新后新进程的启动参数：等待旧进程释放单实例锁后再接管。
pub const AFTER_UPDATE_ARG: &str = "--after-update";

const GITHUB_HOST: &str = "github.com";
const GITHUB_REPO: &str = "xstar-ovo/RustPin";

fn release_page_url(tag: &str) -> String {
    format!("https://{GITHUB_HOST}/{GITHUB_REPO}/releases/tag/{tag}")
}

fn asset_url(tag: &str, name: &str) -> String {
    format!("https://{GITHUB_HOST}/{GITHUB_REPO}/releases/download/{tag}/{name}")
}

/// 当前平台在 GitHub Release 中对应的更新器资产（裸可执行文件与校验文件）。
/// 仅 Windows 与 macOS 发布打包产物，其他平台不支持在线更新。
fn release_assets() -> Option<(&'static str, &'static str)> {
    #[cfg(target_os = "windows")]
    {
        Some(("rustshot.exe", "rustshot.exe.sha256"))
    }
    #[cfg(target_os = "macos")]
    {
        Some(if cfg!(target_arch = "aarch64") {
            ("rustshot-macos-arm64", "rustshot-macos-arm64.sha256")
        } else {
            ("rustshot-macos-x64", "rustshot-macos-x64.sha256")
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        None
    }
}
const MIN_EXE_SIZE: u64 = 64 * 1024;
const MAX_EXE_SIZE: u64 = 256 * 1024 * 1024;

static INSTALL_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static CACHED_UPDATE: Mutex<Option<AvailableUpdate>> = Mutex::new(None);

/// 已检测到但尚未安装的线上新版本信息（供托盘入口、桌面提示和设置“关于”红点共享）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub latest: String,
    pub url: String,
}

pub fn cached_available_update() -> Option<AvailableUpdate> {
    CACHED_UPDATE.lock().ok().and_then(|g| g.clone())
}

pub fn set_cached_available_update(update: Option<AvailableUpdate>) {
    if let Ok(mut guard) = CACHED_UPDATE.lock() {
        *guard = update;
    }
}

/// 根据一次更新检查结果同步全局新版本缓存；网络失败时保留已有缓存，避免误消红点。
pub fn sync_cached_from_check_result(res: &UpdateCheckResult) {
    match res {
        UpdateCheckResult::UpdateAvailable { latest, url, .. } => {
            set_cached_available_update(Some(AvailableUpdate {
                latest: latest.clone(),
                url: url.clone(),
            }));
        }
        UpdateCheckResult::UpToDate { .. } | UpdateCheckResult::NoReleasePublished { .. } => {
            set_cached_available_update(None);
        }
        UpdateCheckResult::Failed(_) => {}
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum UpdateCheckResult {
    UpToDate {
        current: String,
    },
    UpdateAvailable {
        current: String,
        latest: String,
        url: String,
    },
    NoReleasePublished {
        current: String,
    },
    Failed(String),
}

/// 下载进度（字节）。
#[derive(Debug, Clone, Copy)]
pub struct DownloadProgress {
    pub received: u64,
    pub total: Option<u64>,
}

/// 一次检查结果；仅在主线程合并进配置。
#[derive(Debug)]
pub struct ReleaseCheck {
    pub result: UpdateCheckResult,
}

struct HttpResponse {
    status: u32,
    body: String,
}

// ---------------------------------------------------------------------------
// 版本号与文本解析工具
// ---------------------------------------------------------------------------

/// 解析形如 `v0.2.1` 或 `0.2.1-beta` 的语义化版本号。
pub fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let cleaned = tag.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

/// 版本标签只允许安全字符，防止被拼接进 URL / 路径时注入。
fn is_safe_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// 解析 `https://host[:port]/path` 形式的 URL。
fn parse_https_url(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("https://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        None => (authority, 443),
    };
    Some((host.to_string(), port, path.to_string()))
}

// ---------------------------------------------------------------------------
// 版本检测
// ---------------------------------------------------------------------------

/// 检查 GitHub 最新稳定版；只读取 `/releases/latest` 的跳转地址，不调用 API，避免匿名限流。
pub fn check_latest_release() -> ReleaseCheck {
    let url = format!("https://{GITHUB_HOST}/{GITHUB_REPO}/releases/latest");
    let agent = build_agent(Duration::from_secs(5), Duration::from_secs(15), false);
    let resp = match agent.get(&url).header("Accept", "text/html").call() {
        Ok(resp) => resp,
        Err(error) => {
            return ReleaseCheck {
                result: UpdateCheckResult::Failed(format!(
                    "GitHub：接收响应失败，请检查网络或代理 ({error})"
                )),
            };
        }
    };
    let status = u32::from(resp.status().as_u16());
    let location = resp
        .headers()
        .get("location")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);

    let result = match status {
        301 | 302 | 303 | 307 | 308 => match location.as_deref().and_then(tag_from_latest_location)
        {
            Some(tag) => {
                if is_newer_version(CURRENT_VERSION, &tag) {
                    UpdateCheckResult::UpdateAvailable {
                        current: CURRENT_VERSION.into(),
                        url: release_page_url(&tag),
                        latest: tag,
                    }
                } else {
                    UpdateCheckResult::UpToDate {
                        current: CURRENT_VERSION.into(),
                    }
                }
            }
            None => UpdateCheckResult::NoReleasePublished {
                current: CURRENT_VERSION.into(),
            },
        },
        404 => UpdateCheckResult::NoReleasePublished {
            current: CURRENT_VERSION.into(),
        },
        403 | 429 => UpdateCheckResult::Failed(format!(
            "GitHub 请求被限流或拒绝 (HTTP {status})，请稍后重试"
        )),
        _ => UpdateCheckResult::Failed(format!("GitHub 返回 HTTP {status}")),
    };
    ReleaseCheck { result }
}

/// 从 GitHub `releases/latest` 的跳转地址中提取合法的版本标签。
fn tag_from_latest_location(location: &str) -> Option<String> {
    let (_, tag) = location.split_once("/releases/tag/")?;
    let tag = tag.split(['?', '#']).next()?.trim_end_matches('/');
    (is_safe_tag(tag) && parse_semver(tag).is_some()).then(|| tag.to_string())
}

// ---------------------------------------------------------------------------
// 一键热更新：下载 → SHA-256 校验 → 原子替换 → 重启
// ---------------------------------------------------------------------------

/// 下载并校验指定版本，启动替换脚本。调用方需尽快退出当前进程，
/// 脚本等待单实例句柄释放后替换文件并重启。
pub fn download_and_install(
    tag: &str,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), String> {
    if !is_safe_tag(tag) {
        return Err("版本标签格式非法".into());
    }
    if INSTALL_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return Err("已有更新任务正在进行".into());
    }
    let result = download_and_install_inner(tag, progress);
    if result.is_err() {
        INSTALL_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
    result
}

fn download_and_install_inner(
    tag: &str,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径 ({e})"))?;
    let staged = sibling_path(&exe, "new")?;

    if let Err(err) = download_verified(tag, &staged, progress) {
        let _ = fs::remove_file(&staged);
        return Err(format!("GitHub：{err}"));
    }

    install_staged(&exe, &staged)
}

/// 从 GitHub Releases 下载安装包到 `dest`，并以发布方提供的 `.sha256` 校验完整性。
fn download_verified(
    tag: &str,
    dest: &Path,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), String> {
    let (asset_name, checksum_name) =
        release_assets().ok_or_else(|| "当前平台暂不支持在线更新".to_string())?;

    // 1. 先取校验文件（体积极小），缺失则拒绝更新，杜绝未校验的二进制落盘替换
    let sum_url = asset_url(tag, checksum_name);
    let expected = {
        let resp = https_get_url(&sum_url, 10_000)?;
        match resp.status {
            200 => parse_sha256_text(&resp.body).ok_or("校验文件格式异常")?,
            404 => return Err("该版本未提供 SHA-256 校验文件".into()),
            code => return Err(format!("获取校验文件失败 HTTP {code}")),
        }
    };

    // 2. 流式下载并边下边算 SHA-256
    let exe_url = asset_url(tag, asset_name);
    let actual = download_to_file(&exe_url, dest, progress)?;

    // 3. 摘要比对（防运营商劫持、CDN 脏缓存、断流残包）
    if actual != expected {
        return Err("SHA-256 校验失败，安装包可能被篡改或下载不完整".into());
    }
    Ok(())
}

fn sibling_path(exe: &Path, tag: &str) -> Result<PathBuf, String> {
    let dir = exe.parent().ok_or("无法定位程序所在目录")?;
    let stem = exe
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| APP_IDENTITY.to_ascii_lowercase());
    #[cfg(target_os = "windows")]
    {
        Ok(dir.join(format!("{stem}.{tag}.exe")))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(dir.join(format!("{stem}.{tag}")))
    }
}

/// 通过同目录短脚本等待旧进程退出，再替换可执行文件并启动新版本。
#[cfg(target_os = "windows")]
fn install_staged(exe: &Path, staged: &Path) -> Result<(), String> {
    let mut old = sibling_path(exe, "old")?;
    if old.exists() && fs::remove_file(&old).is_err() {
        old = sibling_path(exe, &format!("old-{}", std::process::id()))?;
    }

    let script = exe.with_extension("update.ps1");
    let script_text = format!(
        r#"$ErrorActionPreference = 'Stop'
$exe = '{}'
$staged = '{}'
$old = '{}'
$parentProcess = Get-Process -Id {} -ErrorAction SilentlyContinue
if ($parentProcess -and -not $parentProcess.WaitForExit(30000)) {{ throw 'Application did not exit in time' }}
$backedUp = $false
try {{
  if (Test-Path -LiteralPath $exe) {{ Move-Item -LiteralPath $exe -Destination $old -Force; $backedUp = $true }}
  Move-Item -LiteralPath $staged -Destination $exe -Force
  Start-Process -FilePath $exe -ArgumentList '{}' -WorkingDirectory (Split-Path -Parent $exe) -WindowStyle Hidden
  Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
}} catch {{
  if ($backedUp) {{
    Remove-Item -LiteralPath $exe -Force -ErrorAction SilentlyContinue
    Move-Item -LiteralPath $old -Destination $exe -Force
    Start-Process -FilePath $exe -WorkingDirectory (Split-Path -Parent $exe) -WindowStyle Hidden
  }}
  throw
}} finally {{ Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue }}
"#,
        exe.to_string_lossy().replace('\'', "''"),
        staged.to_string_lossy().replace('\'', "''"),
        old.to_string_lossy().replace('\'', "''"),
        std::process::id(),
        AFTER_UPDATE_ARG
    );
    fs::write(&script, format!("\u{feff}{script_text}"))
        .map_err(|e| format!("无法创建更新脚本 ({e})"))?;
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script);
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000).spawn().map_err(|e| {
        let _ = fs::remove_file(&script);
        format!("无法启动更新替换程序 ({e})")
    })?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn install_staged(exe: &Path, staged: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(staged)
        .map_err(|e| format!("读取更新文件权限失败 ({e})"))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(staged, perms).map_err(|e| format!("设置更新文件可执行权限失败 ({e})"))?;

    let mut old = sibling_path(exe, "old")?;
    if old.exists() && fs::remove_file(&old).is_err() {
        old = sibling_path(exe, &format!("old-{}", std::process::id()))?;
    }
    let script = exe.with_extension("update.sh");
    let pid = std::process::id();
    let script_text = format!(
        r#"#!/bin/sh
set -e
EXE='{exe}'
STAGED='{staged}'
OLD='{old}'
PID='{pid}'
i=0
while kill -0 "$PID" 2>/dev/null && [ "$i" -lt 60 ]; do
  sleep 0.5
  i=$((i + 1))
done
if [ -e "$EXE" ]; then mv -f "$EXE" "$OLD"; fi
mv -f "$STAGED" "$EXE"
chmod +x "$EXE"
nohup "$EXE" '{arg}' >/dev/null 2>&1 &
rm -f "$OLD" "$0"
"#,
        exe = exe.to_string_lossy().replace('\'', "'\"'\"'"),
        staged = staged.to_string_lossy().replace('\'', "'\"'\"'"),
        old = old.to_string_lossy().replace('\'', "'\"'\"'"),
        arg = AFTER_UPDATE_ARG,
    );
    fs::write(&script, script_text).map_err(|e| format!("无法创建更新脚本 ({e})"))?;
    Command::new("/bin/sh").arg(&script).spawn().map_err(|e| {
        let _ = fs::remove_file(&script);
        format!("无法启动更新替换程序 ({e})")
    })?;
    Ok(())
}

/// 启动时清理上次热更新残留的旧版本备份文件（文件可能仍被占用，后台短暂重试）。
pub fn cleanup_stale_update_files() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent().map(Path::to_path_buf) else {
        return;
    };
    let stem = exe
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| APP_IDENTITY.to_ascii_lowercase());

    std::thread::spawn(move || {
        let old_prefix = format!("{stem}.old");
        let suffix = if cfg!(target_os = "windows") {
            ".exe"
        } else {
            ""
        };
        for _ in 0..20 {
            let Ok(entries) = fs::read_dir(&dir) else {
                return;
            };
            let mut pending = false;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                let stale = name == format!("{old_prefix}{suffix}")
                    || (name
                        .strip_prefix(&format!("{old_prefix}-"))
                        .and_then(|s| s.strip_suffix(suffix))
                        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())));
                if stale && fs::remove_file(entry.path()).is_err() {
                    pending = true;
                }
            }
            if !pending {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
}

// ---------------------------------------------------------------------------
// 跨平台 HTTPS 客户端封装（`ureq` + 系统原生 TLS）
// ---------------------------------------------------------------------------

fn build_agent(
    connect_timeout: Duration,
    global_timeout: Duration,
    follow_redirects: bool,
) -> ureq::Agent {
    let max_redirects = if follow_redirects { 10 } else { 0 };
    let mut builder = ureq::Agent::config_builder()
        .timeout_connect(Some(connect_timeout))
        .timeout_global(Some(global_timeout))
        .max_redirects(max_redirects)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .user_agent(format!("{APP_IDENTITY}/{CURRENT_VERSION}"))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        );
    if let Some(proxy) =
        rustshot_platform::system_proxy_url().and_then(|url| ureq::Proxy::new(&url).ok())
    {
        builder = builder.proxy(Some(proxy));
    }
    builder.build().into()
}

fn is_valid_binary_header(header: &[u8]) -> bool {
    #[cfg(target_os = "windows")]
    {
        header.len() >= 2 && &header[..2] == b"MZ"
    }
    #[cfg(target_os = "macos")]
    {
        header.len() >= 4
            && matches!(
                [header[0], header[1], header[2], header[3]],
                [0xFE, 0xED, 0xFA, 0xCF]
                    | [0xCF, 0xFA, 0xED, 0xFE]
                    | [0xFE, 0xED, 0xFA, 0xCE]
                    | [0xCE, 0xFA, 0xED, 0xFE]
                    | [0xCA, 0xFE, 0xBA, 0xBE]
            )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = header;
        false
    }
}

fn https_get_url(url: &str, timeout_ms: i32) -> Result<HttpResponse, String> {
    let _ = parse_https_url(url).ok_or("非法的下载地址")?;
    let timeout = Duration::from_millis(timeout_ms.max(1_000) as u64);
    let agent = build_agent(
        timeout,
        timeout.saturating_add(Duration::from_secs(5)),
        true,
    );
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("接收响应失败，请检查网络或代理 ({e})"))?;
    let status = u32::from(resp.status().as_u16());
    let mut body = Vec::new();
    let mut reader = resp.into_body().into_reader().take(512 * 1024);
    reader
        .read_to_end(&mut body)
        .map_err(|e| format!("读取响应失败 ({e})"))?;
    Ok(HttpResponse {
        status,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// 流式下载到文件并同步计算 SHA-256，返回小写十六进制摘要。
fn download_to_file(
    url: &str,
    dest: &Path,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<String, String> {
    let _ = parse_https_url(url).ok_or("非法的下载地址")?;
    let agent = build_agent(Duration::from_secs(30), Duration::from_secs(600), true);
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("接收响应失败，请检查网络或代理 ({e})"))?;
    let status = u32::from(resp.status().as_u16());
    match status {
        200 => {}
        404 => return Err("该版本未提供当前平台的安装包".into()),
        code => return Err(format!("下载失败 HTTP {code}")),
    }

    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0);
    if let Some(n) = total {
        if n > MAX_EXE_SIZE {
            return Err("安装包体积异常".into());
        }
    }

    let mut file =
        File::create(dest).map_err(|e| format!("无法写入程序目录，可能无写入权限 ({e})"))?;
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut header = [0u8; 4];
    let mut header_len = 0usize;
    let mut buf = vec![0u8; 64 * 1024];
    let mut reader = resp.into_body().into_reader();

    progress(DownloadProgress { received, total });
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|_| "下载中断，请检查网络后重试".to_string())?;
        if read == 0 {
            break;
        }
        let chunk = &buf[..read];
        let take = (header.len() - header_len).min(chunk.len());
        header[header_len..header_len + take].copy_from_slice(&chunk[..take]);
        header_len += take;
        hasher.update(chunk);
        file.write_all(chunk)
            .map_err(|e| format!("写入安装包失败 ({e})"))?;
        received += read as u64;
        if received > MAX_EXE_SIZE {
            return Err("安装包体积异常".into());
        }
        progress(DownloadProgress { received, total });
    }

    file.flush().map_err(|e| format!("写入安装包失败 ({e})"))?;
    file.sync_all()
        .map_err(|e| format!("保存安装包失败 ({e})"))?;
    drop(file);

    if let Some(n) = total {
        if received != n {
            return Err(format!("下载不完整（{received}/{n} 字节）"));
        }
    }
    if received < MIN_EXE_SIZE || !is_valid_binary_header(&header[..header_len]) {
        return Err("下载内容不是有效的可执行程序".into());
    }
    Ok(hasher.finalize_hex())
}

/// 通过跨平台 HTTPS 通道流式下载模型文件，并把进度回传给设置中心。
///
/// 模型下载不要求可执行文件签名，但仍限制单文件大小，并由调用方在完成后执行
/// SHA-256 或文件结构校验，再将临时文件原子改名到最终路径。
#[allow(dead_code)]
pub fn download_url_to_file(
    url: &str,
    dest: &Path,
    max_size: u64,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), String> {
    let _ = parse_https_url(url).ok_or("非法的模型下载地址")?;
    let agent = build_agent(Duration::from_secs(30), Duration::from_secs(600), true);
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("接收响应失败，请检查网络或代理 ({e})"))?;
    let status = u32::from(resp.status().as_u16());
    match status {
        200 => {}
        404 => return Err("ModelScope 文件不存在".into()),
        code => return Err(format!("模型下载失败 HTTP {code}")),
    }
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0);
    if total.is_some_and(|n| n > max_size) {
        return Err("模型文件体积超过限制".into());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建模型目录失败：{e}"))?;
    }
    let mut file = File::create(dest).map_err(|e| format!("创建模型临时文件失败：{e}"))?;
    let mut received = 0u64;
    let mut buf = vec![0u8; 128 * 1024];
    let mut reader = resp.into_body().into_reader();
    progress(DownloadProgress { received, total });
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|_| "模型下载中断".to_string())?;
        if read == 0 {
            break;
        }
        received = received.saturating_add(read as u64);
        if received > max_size {
            return Err("模型文件体积超过限制".into());
        }
        file.write_all(&buf[..read])
            .map_err(|e| format!("写入模型文件失败：{e}"))?;
        progress(DownloadProgress { received, total });
    }
    file.flush()
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("保存模型文件失败：{e}"))?;
    if total.is_some_and(|n| n != received) {
        return Err(format!("模型下载不完整（{received}/{:?} 字节）", total));
    }
    Ok(())
}
