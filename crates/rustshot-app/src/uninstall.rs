//! 应用内卸载：清除用户数据与系统残留，并在进程退出后删除应用本体。

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::config::AppConfig;

const KNOWN_DATA_ENTRIES: &[&str] = &[
    "config.toml",
    "error.log",
    "logs",
    "history",
    "models",
    "pictures",
    ".rustshot_write_probe",
    ".data_dir",
];

#[derive(Default)]
struct CleanupReport {
    errors: Vec<String>,
}

impl CleanupReport {
    fn record(&mut self, path: &Path, result: io::Result<()>) {
        match result {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => self
                .errors
                .push(format!("删除 {} 失败：{err}", path.display())),
        }
    }

    fn into_result(self) -> Result<(), String> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self.errors.join("；"))
        }
    }
}

/// 执行卸载清理并安排退出后删除应用本体。
///
/// 调用前应用仍可继续运行；返回 `Ok(())` 后，调用方应让主进程退出。
pub fn uninstall_all() -> Result<(), String> {
    crate::logging::suspend_file_logging();

    let mut report = CleanupReport::default();
    if let Err(err) = crate::config::apply_auto_start(false, false) {
        return Err(format!("移除开机自启失败：{err}"));
    }

    cleanup_data_dirs(&mut report);
    cleanup_temp_files(&mut report);
    cleanup_platform_leftovers(&mut report);

    report.into_result()?;

    let exe = std::env::current_exe().map_err(|err| format!("无法定位应用本体：{err}"))?;
    schedule_self_delete(&exe)?;
    Ok(())
}

fn remove_path(path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let result = if metadata.file_type().is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    match result {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn dir_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']).to_string();
    if cfg!(target_os = "windows") {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed
    }
}

fn cleanup_data_dirs(report: &mut CleanupReport) {
    let default_dir = AppConfig::default_app_data_dir();
    let current_dir = AppConfig::app_data_dir();
    let mut dirs = vec![current_dir, default_dir.clone()];
    let mut seen = HashSet::new();
    dirs.retain(|dir| seen.insert(dir_key(dir)));

    for dir in &dirs {
        cleanup_data_dir(dir, report);
    }

    // 默认目录下的数据目录指针统一清理。
    let pointer = default_dir.join(".data_dir");
    report.record(&pointer, remove_path(&pointer));

    // 仅在目录为空时删除；自定义数据目录若指向共享文件夹，保留其中无关文件。
    for dir in dirs.iter().rev() {
        match fs::remove_dir(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {}
        }
    }
}

fn cleanup_data_dir(dir: &Path, report: &mut CleanupReport) {
    for entry in KNOWN_DATA_ENTRIES {
        let path = dir.join(entry);
        report.record(&path, remove_path(&path));
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let stale_atomic = name.starts_with("config.toml.tmp.")
            || name.starts_with("error.log.tmp.")
            || name.starts_with(".data_dir.tmp.");
        if stale_atomic {
            let path = entry.path();
            report.record(&path, remove_path(&path));
        }
    }
}

fn cleanup_temp_files(report: &mut CleanupReport) {
    let temp_dir = std::env::temp_dir();
    let Ok(entries) = fs::read_dir(&temp_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("rustshot_") {
            let path = entry.path();
            report.record(&path, remove_path(&path));
        }
    }
}

#[cfg(target_os = "macos")]
fn cleanup_platform_leftovers(report: &mut CleanupReport) {
    use rustshot_platform::APP_IDENTITY;

    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        let launch_agent = home.join("Library").join("LaunchAgents").join(format!(
            "com.xstar-ovo.{}.plist",
            APP_IDENTITY.to_ascii_lowercase()
        ));
        report.record(&launch_agent, remove_path(&launch_agent));
        let cache_dir = home.join("Library").join("Caches").join(APP_IDENTITY);
        report.record(&cache_dir, remove_path(&cache_dir));
    }
}

#[cfg(not(target_os = "macos"))]
fn cleanup_platform_leftovers(_report: &mut CleanupReport) {}

#[cfg(target_os = "macos")]
fn app_bundle_for_exe(exe: &Path) -> Option<PathBuf> {
    exe.ancestors().skip(1).find_map(|dir| {
        let name = dir.file_name()?.to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".app") {
            Some(dir.to_path_buf())
        } else {
            None
        }
    })
}

#[cfg(not(target_os = "macos"))]
fn app_bundle_for_exe(_exe: &Path) -> Option<PathBuf> {
    None
}

fn self_delete_targets(exe: &Path) -> Vec<PathBuf> {
    if let Some(bundle) = app_bundle_for_exe(exe) {
        return vec![bundle];
    }

    let mut targets = vec![exe.to_path_buf()];
    let Some(dir) = exe.parent() else {
        return targets;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return targets;
    };
    let stem = exe
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let ext = if cfg!(target_os = "windows") {
        ".exe"
    } else {
        ""
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if is_stale_update_file(&name, &stem, ext) {
            let path = entry.path();
            if path != exe {
                targets.push(path);
            }
        }
    }
    targets
}

fn is_stale_update_file(name: &str, stem: &str, ext: &str) -> bool {
    let new_name = format!("{stem}.new{ext}");
    let old_name = format!("{stem}.old{ext}");
    let old_prefix = format!("{stem}.old-");
    let ps1 = format!("{stem}.update.ps1");
    let sh = format!("{stem}.update.sh");

    if name == new_name || name == old_name || name == ps1 || name == sh {
        return true;
    }
    if name.starts_with(&old_prefix) && name.ends_with(ext) {
        let end = name.len() - ext.len();
        let suffix = &name[old_prefix.len()..end];
        return !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_digit());
    }
    false
}

#[cfg(target_os = "windows")]
fn ps_escape(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

#[cfg(target_os = "macos")]
fn sh_escape(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "'\"'\"'")
}

#[cfg(target_os = "windows")]
fn schedule_self_delete(exe: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let targets = self_delete_targets(exe);
    let pid = std::process::id();
    let script_path = std::env::temp_dir().join(format!("rustshot_uninstall_{pid}.ps1"));

    let mut script = String::from("\u{feff}$ErrorActionPreference = 'SilentlyContinue'\n");
    script.push_str(&format!(
        "$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue\n"
    ));
    script.push_str("if ($p) { $p.WaitForExit(60000) | Out-Null }\n");
    script.push_str("Start-Sleep -Milliseconds 300\n");
    script.push_str("$targets = @(\n");
    for target in &targets {
        script.push_str(&format!("    '{}'\n", ps_escape(target)));
    }
    script.push_str(")\n");
    script.push_str("foreach ($t in $targets) {\n");
    script.push_str("    for ($i = 0; $i -lt 20; $i++) {\n");
    script.push_str("        if (-not (Test-Path -LiteralPath $t)) { break }\n");
    script.push_str(
        "        Remove-Item -LiteralPath $t -Recurse -Force -ErrorAction SilentlyContinue\n",
    );
    script.push_str("        if (Test-Path -LiteralPath $t) { Start-Sleep -Milliseconds 250 }\n");
    script.push_str("    }\n");
    script.push_str("}\n");
    if let Some(parent) = exe.parent() {
        if parent.parent().is_some() {
            // 仅删除空目录，避免误删用户共享目录（如把 exe 放在 Downloads 等）。
            script.push_str(&format!(
                "try {{ [System.IO.Directory]::Delete('{}') }} catch {{}}\n",
                ps_escape(parent)
            ));
        }
    }
    script
        .push_str("Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue\n");

    if let Err(err) = fs::write(&script_path, script) {
        return Err(format!("无法写入卸载清理脚本：{err}"));
    }

    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script_path)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.creation_flags(0x0800_0000);

    match command.spawn() {
        Ok(_) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&script_path);
            Err(format!("无法启动卸载清理脚本：{err}"))
        }
    }
}

#[cfg(target_os = "macos")]
fn schedule_self_delete(exe: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let bundle = app_bundle_for_exe(exe);
    let targets = match &bundle {
        Some(bundle) => vec![bundle.clone()],
        None => self_delete_targets(exe),
    };
    let pid = std::process::id();
    let script_path = std::env::temp_dir().join(format!("rustshot_uninstall_{pid}.sh"));

    let mut script = String::from("#!/bin/sh\n");
    script.push_str(&format!(
        "PID={pid}\ni=0\nwhile kill -0 \"$PID\" 2>/dev/null && [ $i -lt 120 ]; do sleep 0.5; i=$((i+1)); done\nsleep 0.2\n"
    ));
    for target in &targets {
        script.push_str(&format!("rm -rf -- '{}'\n", sh_escape(target)));
    }
    if bundle.is_none() {
        if let Some(parent) = exe.parent() {
            if parent.parent().is_some() {
                script.push_str(&format!(
                    "rmdir '{}' 2>/dev/null || true\n",
                    sh_escape(parent)
                ));
            }
        }
    }
    script.push_str("rm -f -- \"$0\"\n");

    if let Err(err) = fs::write(&script_path, script) {
        return Err(format!("无法写入卸载清理脚本：{err}"));
    }
    if let Err(err) = fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700)) {
        let _ = fs::remove_file(&script_path);
        return Err(format!("无法设置卸载清理脚本权限：{err}"));
    }

    let mut command = Command::new("/bin/sh");
    command
        .arg(&script_path)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match command.spawn() {
        Ok(_) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&script_path);
            Err(format!("无法启动卸载清理脚本：{err}"))
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn schedule_self_delete(_exe: &Path) -> Result<(), String> {
    Err("当前平台不支持应用内卸载".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rustshot_uninstall_test_{tag}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn remove_path_handles_missing_files_and_directories() {
        let root = temp_test_dir("remove");
        let file = root.join("a.txt");
        fs::write(&file, "x").unwrap();
        let dir = root.join("sub");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("b.txt"), "y").unwrap();

        remove_path(&file).unwrap();
        assert!(!file.exists());
        remove_path(&dir).unwrap();
        assert!(!dir.exists());
        remove_path(&root.join("missing")).unwrap();

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn cleanup_data_dir_removes_known_entries_and_keeps_unrelated_files() {
        let root = temp_test_dir("data");
        fs::write(root.join("config.toml"), "x").unwrap();
        fs::write(root.join("config.toml.tmp.123"), "x").unwrap();
        fs::write(root.join("error.log"), "x").unwrap();
        fs::create_dir_all(root.join("logs")).unwrap();
        fs::write(root.join("logs").join("a.log"), "x").unwrap();
        fs::create_dir_all(root.join("history")).unwrap();
        fs::write(root.join("history").join("index.tsv"), "x").unwrap();
        fs::create_dir_all(root.join("models")).unwrap();
        fs::write(root.join("models").join("model.onnx"), "x").unwrap();
        fs::create_dir_all(root.join("pictures")).unwrap();
        fs::write(root.join("pictures").join("shot.png"), "x").unwrap();
        fs::write(root.join(".rustshot_write_probe"), "x").unwrap();
        fs::write(root.join(".data_dir"), "x").unwrap();
        fs::write(root.join("notes.txt"), "keep").unwrap();

        let mut report = CleanupReport::default();
        cleanup_data_dir(&root, &mut report);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        for entry in KNOWN_DATA_ENTRIES {
            assert!(
                !root.join(entry).exists(),
                "{entry} should have been removed"
            );
        }
        assert!(!root.join("config.toml.tmp.123").exists());
        assert_eq!(fs::read_to_string(root.join("notes.txt")).unwrap(), "keep");

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn recognizes_stale_update_files() {
        assert!(is_stale_update_file("rustshot.new.exe", "rustshot", ".exe"));
        assert!(is_stale_update_file("rustshot.old.exe", "rustshot", ".exe"));
        assert!(is_stale_update_file(
            "rustshot.old-123.exe",
            "rustshot",
            ".exe"
        ));
        assert!(is_stale_update_file(
            "rustshot.update.ps1",
            "rustshot",
            ".exe"
        ));
        assert!(is_stale_update_file(
            "rustshot.update.sh",
            "rustshot",
            ".exe"
        ));
        assert!(!is_stale_update_file(
            "rustshot.old-abc.exe",
            "rustshot",
            ".exe"
        ));
        assert!(!is_stale_update_file("unrelated.txt", "rustshot", ".exe"));
    }
}
