//! 跨平台主控制器消息总线。
//!
//! 各后台线程、平台桥接窗口与 Slint UI 回调统一通过类型安全的 [`ControllerMsg`] 队列投递到主线程，
//! 并由主线程注册的唤醒回调即时唤醒（Slint 主循环使用 `slint::invoke_from_event_loop`）。

use std::sync::{Arc, Mutex, OnceLock};

use rustshot_core::CapturedFrame;

type Waker = Arc<dyn Fn() + Send + Sync>;

static QUEUE: OnceLock<Mutex<Vec<ControllerMsg>>> = OnceLock::new();
static WAKER: OnceLock<Mutex<Option<Waker>>> = OnceLock::new();

/// 由各后台线程、平台桥接窗口或 Slint UI 回调投递给主控制器的强类型消息。
pub(crate) enum ControllerMsg {
    AppEvent(crate::app_events::AppEvent),
    TrayLeftClick,
    TrayRightClick,
    HotkeyPressed(i32),
    SystemThemeChanged,
    SystemTimeOrPowerChanged,
    CaptureDone,
    PinAnnotate {
        pin_id: u64,
        frame: CapturedFrame,
    },
    RecordBarEvent(crate::record_ui::RecordBarEvent),
    RecordFinished(Box<crate::record_ui::RecordFinishNotice>),
    StitchBarEvent(crate::stitch_ui::StitchBarEvent),
    UpdateStateChanged,
    SettingsApply,
    SaveSettingsWindowPos(Option<rustshot_core::PhysicalPoint>),
    HistoryPin(CapturedFrame),
    HistoryPinText(String),
    ArchiveHistory {
        frame: CapturedFrame,
        category: crate::history::HistoryCategory,
        kind: &'static str,
    },
    ClipboardUpdated,
    BgUpdateDone {
        started_at: u64,
        check: crate::updater::ReleaseCheck,
    },
    OpenHistorySettings,
    OpenUpdateSettings,
    CopyTextDone(Result<String, String>),
}

fn queue() -> &'static Mutex<Vec<ControllerMsg>> {
    QUEUE.get_or_init(|| Mutex::new(Vec::new()))
}

fn waker() -> &'static Mutex<Option<Waker>> {
    WAKER.get_or_init(|| Mutex::new(None))
}

/// 注册（或替换）主线程唤醒回调；替换后立即唤醒以防注册前已有消息入队。
pub(crate) fn set_waker(callback: impl Fn() + Send + Sync + 'static) {
    let has_pending = queue().lock().is_ok_and(|q| !q.is_empty());
    if let Ok(mut slot) = waker().lock() {
        *slot = Some(Arc::new(callback));
    }
    if has_pending {
        wake();
    }
}

/// 清空唤醒回调（主控制器退出前调用，避免悬垂句柄）。
pub(crate) fn clear_waker() {
    if let Ok(mut slot) = waker().lock() {
        *slot = None;
    }
}

fn wake() {
    // 锁外调用回调，避免回调内重入 send/wake 或切换事件循环时自死锁。
    let cb = waker().lock().ok().and_then(|slot| slot.clone());
    if let Some(cb) = cb {
        cb();
    }
}

/// 线程安全地向主控制器投递一条强类型消息并触发唤醒。
pub(crate) fn send(msg: ControllerMsg) {
    if let Ok(mut q) = queue().lock() {
        q.push(msg);
    }
    wake();
}

/// 取出当前所有待处理消息（按 FIFO 顺序）。
pub(crate) fn drain() -> Vec<ControllerMsg> {
    match queue().lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => Vec::new(),
    }
}
