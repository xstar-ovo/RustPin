//! macOS 单实例锁实现（基于 POSIX `flock` 排他非阻塞文件锁）。

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

use crate::error::PlatformError;
use crate::traits::InstanceLock;
use crate::APP_IDENTITY;

/// 通过 `flock(LOCK_EX | LOCK_NB)` 确保单实例运行，Drop 时关闭文件描述符自动释放锁。
pub struct MacosInstance {
    _file: File,
}

unsafe impl Send for MacosInstance {}

impl InstanceLock for MacosInstance {
    fn acquire() -> Result<Self, PlatformError> {
        let path = lock_file_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)?;

        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                return Err(PlatformError::AlreadyRunning);
            }
            return Err(PlatformError::Io(err));
        }
        let _ = file.set_len(0);
        let _ = file.seek(SeekFrom::Start(0));
        let _ = write!(file, "{}", std::process::id());
        let _ = file.flush();
        Ok(Self { _file: file })
    }
}

fn lock_file_path() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Caches")
            .join(APP_IDENTITY)
            .join("instance.lock");
    }
    std::env::temp_dir().join(format!(
        "{}.instance.lock",
        APP_IDENTITY.to_ascii_lowercase()
    ))
}

/// 二次启动时唤起已运行的 RustPin 并给出提示。
pub fn handle_second_instance() {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

    let activated = fs::read_to_string(lock_file_path())
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .and_then(|pid| NSRunningApplication::runningApplicationWithProcessIdentifier(pid))
        .map(|app| {
            app.unhide();
            app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows)
        })
        .unwrap_or(false);

    let message = if activated {
        "RustPin 已在运行，已唤起现有实例。"
    } else {
        "RustPin 已在运行。"
    };
    let _ = rfd::MessageDialog::new()
        .set_title("RustPin")
        .set_description(message)
        .set_level(rfd::MessageLevel::Info)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}
