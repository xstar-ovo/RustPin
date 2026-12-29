//! 应用配置持久化模块。
//!
//! 职责划分：
//! - mod.rs：[AnnotationPrefs]、[AppConfig] 结构定义、默认值、读写入口与外部配置转换；
//! - `toml_io`：零依赖手写 TOML 序列化与反序列化；
//! - migrate：配置与数据根目录切换及迁移逻辑；
//! - keys：字符串转义、主题色校验与枚举 key 互转。

mod keys;
mod migrate;
mod shortcuts;
mod toml_io;

#[allow(unused_imports)]
pub use keys::parse_theme_color;
pub use migrate::DataDirSwitchOutcome;
pub use shortcuts::{
    current_system_shortcuts, find_shortcut_conflict, get_shortcut_value, matches_system_key,
    matches_system_mouse, reset_global_shortcuts, reset_system_shortcuts, set_shortcut_value,
    shortcut_meta, sync_runtime_system_shortcuts, ShortcutScope, SystemShortcuts, ALL_SHORTCUTS,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use rustshot_core::{PhysicalPoint, PhysicalRect, Rgba};
use rustshot_ocr::{
    AiApiProtocol, AiVisionOcrConfig, LocalOcrConfig, OcrConfig, OcrProviderKind, PpOcrConfig,
    WindowsOcrConfig,
};
use rustshot_platform::{
    atomic_write_file, auto_start_needs_sync, default_app_data_dir, is_builtin_admin_account,
    is_process_elevated, local_datetime_stamp, set_auto_start, AutoStartMode,
    DEFAULT_CAPTURE_HOTKEY, DEFAULT_PIN_HOTKEY, DEFAULT_QUICK_COPY_HOTKEY,
    DEFAULT_TOGGLE_PINS_HOTKEY,
};

use crate::canvas::{
    ArrowStyle, LineStyle, MosaicEffect, ShapeKind, StepFormat, StrokeMode, COLOR_PALETTE,
};

use self::migrate::resolve_initial_data_dir;

pub(super) const DATA_DIR_POINTER_FILE: &str = ".data_dir";

pub(super) static ACTIVE_DATA_DIR: OnceLock<RwLock<PathBuf>> = OnceLock::new();
static SAVE_LOCK: Mutex<()> = Mutex::new(());
/// 标注工具样式持久化偏好（粗细、颜色、线型、箭头、圆角、字号、序号、马赛克、水印与子工具记忆）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationPrefs {
    pub palette: [Rgba; 6],
    pub color: Rgba,
    pub thickness: u32,
    pub shape_kind: ShapeKind,
    pub shape_filled: bool,
    pub shape_corner_radius: u32,
    pub line_style: LineStyle,
    pub arrow_style: ArrowStyle,
    pub text_size: u32,
    pub text_bold: bool,
    pub text_italic: bool,
    pub text_outline: bool,
    pub step_format: StepFormat,
    pub step_size: u32,
    pub mosaic_mode: StrokeMode,
    pub mosaic_effect: MosaicEffect,
    pub mosaic_strength: u32,
    pub mosaic_brush_size: u32,
    pub eraser_mode: StrokeMode,
    pub eraser_size: u32,
    pub watermark_text: String,
    pub watermark_color: Rgba,
    pub watermark_size: u32,
    pub watermark_opacity: u8,
    pub watermark_angle: i32,
    pub watermark_spacing: u32,
    pub arrow_group_polyline: bool,
    pub text_group_watermark: bool,
}

impl Default for AnnotationPrefs {
    fn default() -> Self {
        Self {
            palette: COLOR_PALETTE,
            color: Rgba::new(0xD9, 0x4B, 0x38, 0xFF),
            thickness: 6,
            shape_kind: ShapeKind::Rect,
            shape_filled: false,
            shape_corner_radius: 0,
            line_style: LineStyle::Solid,
            arrow_style: ArrowStyle::OpenSingle,
            text_size: 50,
            text_bold: true,
            text_italic: false,
            text_outline: true,
            step_format: StepFormat::Arabic,
            step_size: 36,
            mosaic_mode: StrokeMode::Rect,
            mosaic_effect: MosaicEffect::Pixelate,
            mosaic_strength: 14,
            mosaic_brush_size: 24,
            eraser_mode: StrokeMode::Brush,
            eraser_size: 16,
            watermark_text: "仅供内部使用".into(),
            watermark_color: Rgba::new(0x88, 0x90, 0x9E, 0xFF),
            watermark_size: 24,
            watermark_opacity: 28,
            watermark_angle: -30,
            watermark_spacing: 90,
            arrow_group_polyline: false,
            text_group_watermark: false,
        }
    }
}

/// 应用全局持久化配置（零外部序列化依赖，以标准 TOML 键值落盘至 `<DataDir>/config.toml`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub auto_save: bool,
    pub save_dir: String,
    /// 录屏成品输出目录；空串表示回退默认录屏目录（系统视频目录，不可用时回退系统图片目录）。
    pub record_save_dir: String,
    pub file_prefix: String,
    pub save_name_format: String,
    pub pin_card_style: String,
    pub pin_double_click: String,
    pub pin_default_topmost: bool,
    pub ocr_engine: String,
    pub ocr_fallback_windows: bool,
    pub local_ocr_bridge: String,
    pub local_ocr_exe: String,
    pub local_ocr_dir: String,
    pub pp_ocr_worker: String,
    pub pp_ocr_models: String,
    pub pp_ocr_model_size: String,
    pub ai_ocr_protocol: String,
    pub ai_ocr_endpoint: String,
    pub ai_ocr_model: String,
    pub ai_ocr_api_key: String,
    pub auto_start: bool,
    /// 是否以管理员权限运行（Windows 开启后配合自启自动走免 UAC 任务计划程序）。
    pub run_as_admin: bool,
    /// 最近一次登记开机自启时的可执行文件路径（用于便携版移动目录后自动接管）。
    pub auto_start_exe: String,
    /// 是否在启动进入系统托盘后显示提示通知。
    pub notify_on_startup: bool,
    /// 界面主题模式：`light` / `dark` / `system`。
    pub theme_mode: String,
    /// 启动时自动检查新版本并展示托盘/红点/桌面提醒（关闭后仍可手动检查更新）。
    pub auto_check_update: bool,
    /// 用户选择暂不提醒的版本标签（例如 `v0.4.0`）。
    pub ignored_update_version: String,
    /// 自动检查频率：`daily` / `weekly` / `manual`。
    pub update_check_interval: String,
    /// 最近一次成功检查的 Unix 时间戳（秒）。
    pub last_check_time: u64,
    /// 跳过提醒的版本标签。
    pub skipped_version: String,
    /// 下次自动重试时间及连续失败次数。
    pub update_retry_at: u64,
    pub update_failures: u8,
    pub show_shortcut_guide: bool,
    pub default_window_snap: bool,
    pub hotkey_capture: String,
    pub hotkey_quick_copy: String,
    /// 延迟截图的全局快捷键，留空表示未绑定。
    pub hotkey_delayed_capture: String,
    /// 截取全屏的全局快捷键，留空表示未绑定。
    pub hotkey_fullscreen: String,
    /// 屏幕录制的全局快捷键，留空表示未绑定。
    pub hotkey_record: String,
    /// 演示画布的全局快捷键，留空表示未绑定。
    pub hotkey_demo_canvas: String,
    /// 图片编辑器的全局快捷键，留空表示未绑定。
    pub hotkey_image_editor: String,
    pub hotkey_pin: String,
    pub hotkey_toggle_pins: String,
    /// 恢复上次关闭贴图的全局快捷键，留空表示未绑定。
    pub hotkey_restore_pin: String,
    /// 打开历史记录的全局快捷键，留空表示未绑定。
    pub hotkey_open_history: String,
    /// 应用内系统快捷键配置（通用操作 / 截图与标注 / 录屏控制）。
    pub sys_shortcuts: SystemShortcuts,
    pub recent_colors: Vec<String>,
    pub last_selection: Option<PhysicalRect>,
    /// 设置中心窗口上次拖动后的物理坐标（左上角）；`None` 表示首次打开时按主屏工作区居中。
    pub settings_window_pos: Option<PhysicalPoint>,
    pub annotation: AnnotationPrefs,
    /// 上次录屏选择的开始前延迟（秒）：0 / 1 / 2 / 3 / 5 / 10，默认 0（无延迟）。
    pub record_delay_secs: u32,
    /// 上次录屏选择的容器格式：`mp4` / `gif`，默认 `mp4`。
    pub record_format: String,
    /// 上次录屏选择的帧率（15 / 24 / 30 / 60），默认最高帧率 60。
    pub record_fps: u32,
    /// 上次录屏是否开启系统声音采集。
    pub record_system_audio: bool,
    /// 上次录屏是否开启麦克风录音。
    pub record_mic_audio: bool,
    /// 上次录屏是否开启键鼠实时提示 HUD。
    pub record_show_input_hud: bool,
    /// 历史记录保留天数（1-999），默认 7 天。
    pub history_retention_days: u32,
}

/// 设置中心提交的增量配置变更：仅覆盖 base 与 next 间发生变化的字段。
pub struct ConfigPatch {
    base: AppConfig,
    next: AppConfig,
    replace: bool,
}

impl ConfigPatch {
    pub fn diff(base: AppConfig, next: AppConfig) -> Self {
        Self {
            base,
            next,
            replace: false,
        }
    }

    pub fn replace(next: AppConfig) -> Self {
        let base = next.clone();
        Self {
            base,
            next,
            replace: true,
        }
    }

    pub fn apply_to(self, cfg: &mut AppConfig) {
        if self.replace {
            *cfg = self.next;
            return;
        }
        // 新增 AppConfig 字段时必须同步加入下面的 copy_changed! 列表，否则设置页修改会被静默忽略。
        macro_rules! copy_changed {
            ($($field:ident),* $(,)?) => {
                $(
                    if self.base.$field != self.next.$field {
                        cfg.$field = self.next.$field;
                    }
                )*
            };
        }
        copy_changed!(
            auto_save,
            save_dir,
            record_save_dir,
            file_prefix,
            save_name_format,
            pin_card_style,
            pin_double_click,
            pin_default_topmost,
            ocr_engine,
            ocr_fallback_windows,
            local_ocr_bridge,
            local_ocr_exe,
            local_ocr_dir,
            pp_ocr_worker,
            pp_ocr_models,
            pp_ocr_model_size,
            ai_ocr_protocol,
            ai_ocr_endpoint,
            ai_ocr_model,
            ai_ocr_api_key,
            auto_start,
            run_as_admin,
            auto_start_exe,
            notify_on_startup,
            theme_mode,
            auto_check_update,
            ignored_update_version,
            update_check_interval,
            last_check_time,
            skipped_version,
            update_retry_at,
            update_failures,
            show_shortcut_guide,
            default_window_snap,
            hotkey_capture,
            hotkey_quick_copy,
            hotkey_delayed_capture,
            hotkey_fullscreen,
            hotkey_record,
            hotkey_demo_canvas,
            hotkey_image_editor,
            hotkey_pin,
            hotkey_toggle_pins,
            hotkey_restore_pin,
            hotkey_open_history,
            sys_shortcuts,
            recent_colors,
            last_selection,
            settings_window_pos,
            annotation,
            record_delay_secs,
            record_format,
            record_fps,
            record_system_audio,
            record_mic_audio,
            record_show_input_hud,
            history_retention_days,
        );
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            auto_save: false,
            save_dir: default_save_dir().to_string_lossy().into_owned(),
            record_save_dir: String::new(),
            file_prefix: "RustShot".into(),
            save_name_format: "datetime".into(),
            pin_card_style: "elevated".into(),
            pin_double_click: "close".into(),
            pin_default_topmost: true,
            record_delay_secs: 0,
            record_format: "mp4".into(),
            record_fps: 60,
            record_system_audio: true,
            record_mic_audio: false,
            record_show_input_hud: true,
            history_retention_days: crate::history::DEFAULT_RETENTION_DAYS,
            ocr_engine: "local".into(),
            ocr_fallback_windows: true,
            local_ocr_bridge: String::new(),
            local_ocr_exe: String::new(),
            local_ocr_dir: String::new(),
            pp_ocr_worker: String::new(),
            pp_ocr_models: Self::default_app_data_dir()
                .join("models")
                .join("ppocr")
                .join("v6")
                .join("tiny")
                .to_string_lossy()
                .into_owned(),
            pp_ocr_model_size: "tiny".into(),
            ai_ocr_protocol: "openai".into(),
            ai_ocr_endpoint: String::new(),
            ai_ocr_model: String::new(),
            ai_ocr_api_key: String::new(),
            auto_start: false,
            run_as_admin: false,
            auto_start_exe: String::new(),
            notify_on_startup: true,
            theme_mode: "system".into(),
            auto_check_update: true,
            ignored_update_version: String::new(),
            update_check_interval: "daily".into(),
            last_check_time: 0,
            skipped_version: String::new(),
            update_retry_at: 0,
            update_failures: 0,
            show_shortcut_guide: true,
            default_window_snap: false,
            hotkey_capture: DEFAULT_CAPTURE_HOTKEY.into(),
            hotkey_quick_copy: DEFAULT_QUICK_COPY_HOTKEY.into(),
            hotkey_delayed_capture: String::new(),
            hotkey_fullscreen: String::new(),
            hotkey_record: String::new(),
            hotkey_demo_canvas: String::new(),
            hotkey_image_editor: String::new(),
            hotkey_pin: DEFAULT_PIN_HOTKEY.into(),
            hotkey_toggle_pins: DEFAULT_TOGGLE_PINS_HOTKEY.into(),
            hotkey_restore_pin: String::new(),
            hotkey_open_history: String::new(),
            sys_shortcuts: SystemShortcuts::default(),
            recent_colors: Vec::new(),
            last_selection: None,
            settings_window_pos: None,
            annotation: AnnotationPrefs::default(),
        }
    }
}

impl AppConfig {
    /// 获取默认配置与数据根目录（由当前平台实现决定）。
    pub fn default_app_data_dir() -> PathBuf {
        default_app_data_dir()
    }

    /// 获取当前生效的配置与数据根目录（默认 `%APPDATA%\RustShot`，可通过设置迁移至自定义路径）。
    pub fn app_data_dir() -> PathBuf {
        let lock = ACTIVE_DATA_DIR.get_or_init(|| RwLock::new(resolve_initial_data_dir()));
        lock.read()
            .map(|p| p.clone())
            .unwrap_or_else(|_| Self::default_app_data_dir())
    }

    pub fn config_path() -> PathBuf {
        Self::app_data_dir().join("config.toml")
    }

    /// 兜底保存目录（`<DataDir>\pictures`），系统图片/视频目录不可用时使用。
    pub fn pictures_dir() -> PathBuf {
        Self::app_data_dir().join("pictures")
    }

    /// 默认截图目录：系统图片目录，不存在时回退 [`Self::pictures_dir`]。
    pub fn default_screenshot_dir() -> PathBuf {
        rustshot_platform::default_pictures_dir().unwrap_or_else(Self::pictures_dir)
    }

    /// 默认录屏目录：系统视频目录，不存在时回退默认截图目录。
    pub fn default_record_dir() -> PathBuf {
        rustshot_platform::default_videos_dir().unwrap_or_else(Self::default_screenshot_dir)
    }

    /// 截图自动保存目录：`save_dir` 非空时使用自定义路径，否则回退 [`Self::default_screenshot_dir`]。
    pub fn screenshot_output_dir(&self) -> PathBuf {
        resolve_output_dir(&self.save_dir, Self::default_screenshot_dir)
    }

    /// 录屏成品输出目录：`record_save_dir` 非空时使用自定义路径，否则回退 [`Self::default_record_dir`]。
    pub fn record_output_dir(&self) -> PathBuf {
        resolve_output_dir(&self.record_save_dir, Self::default_record_dir)
    }

    /// PP-OCR 模型目录（统一派生自 `<DataDir>\models\ppocr\v6\<size>`）。
    pub fn pp_ocr_models_dir(size: &str) -> PathBuf {
        let normalized =
            if size.eq_ignore_ascii_case("small") || size.eq_ignore_ascii_case("middle") {
                "small"
            } else {
                "tiny"
            };
        Self::app_data_dir()
            .join("models")
            .join("ppocr")
            .join("v6")
            .join(normalized)
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_toml_str(&content)
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        // 所有保存共用同一把锁，并采用同目录原子替换避免半写入文件。
        let _guard = SAVE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        atomic_write_file(path, self.to_toml_string().as_bytes())
    }

    /// 在配置写锁内读取磁盘最新配置，应用变更并原子落盘，返回合并后的完整配置。
    pub fn update<F>(mutate: F) -> std::io::Result<Self>
    where
        F: FnOnce(&mut Self),
    {
        Self::update_at(&Self::config_path(), mutate)
    }

    pub fn update_at<F>(path: &Path, mutate: F) -> std::io::Result<Self>
    where
        F: FnOnce(&mut Self),
    {
        let _guard = SAVE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut cfg = Self::load_from(path);
        mutate(&mut cfg);
        atomic_write_file(path, cfg.to_toml_string().as_bytes())?;
        Ok(cfg)
    }

    /// 更新结果只在 UI 线程合并，不让网络线程覆盖其他用户设置。
    pub fn record_update_check(&mut self, check: &crate::updater::ReleaseCheck, automatic: bool) {
        if let crate::updater::UpdateCheckResult::Failed(error) = &check.result {
            if automatic {
                self.update_failures = self.update_failures.saturating_add(1).min(3);
                self.update_retry_at = crate::update_schedule::unix_now().saturating_add(
                    crate::update_schedule::retry_delay(
                        self.update_failures,
                        &self.update_check_interval,
                        self.last_check_time,
                    ),
                );
                tracing::warn!(%error, failures = self.update_failures, "automatic update check failed; retry scheduled");
            }
        } else {
            self.last_check_time = crate::update_schedule::unix_now();
            self.update_retry_at = 0;
            self.update_failures = 0;
        }
    }

    /// 记录最近取色值（去重并置顶，最多保留 10 条）。
    pub fn push_recent_color(&mut self, color: &str) {
        let trimmed = color.trim();
        if trimmed.is_empty() {
            return;
        }
        self.recent_colors
            .retain(|c| !c.eq_ignore_ascii_case(trimmed));
        self.recent_colors.insert(0, trimmed.to_string());
        self.recent_colors.truncate(10);
    }

    /// 将应用持久化配置转换为 `rustshot-ocr` 运行时配置。
    pub fn to_ocr_config(&self) -> OcrConfig {
        let provider = match self.ocr_engine.as_str() {
            "windows" => OcrProviderKind::WindowsNative,
            "pp_ocr" => OcrProviderKind::PpOcr,
            "ai" => OcrProviderKind::AiVision,
            _ => OcrProviderKind::LocalOcr,
        };
        let opt_path = |s: &str| {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        };
        OcrConfig {
            provider,
            fallback_to_windows: self.ocr_fallback_windows,
            local: LocalOcrConfig {
                ocr_exe_path: opt_path(&self.local_ocr_exe),
                runtime_dir: opt_path(&self.local_ocr_dir),
                bridge_exe: opt_path(&self.local_ocr_bridge),
            },
            windows: WindowsOcrConfig::default(),
            pp_ocr: PpOcrConfig {
                model_dir: Some(Self::pp_ocr_models_dir(&self.pp_ocr_model_size)),
                model_size: self.pp_ocr_model_size.clone(),
                ..PpOcrConfig::default()
            },
            ai_vision: AiVisionOcrConfig {
                protocol: AiApiProtocol::from_key(&self.ai_ocr_protocol),
                endpoint: self.ai_ocr_endpoint.trim().to_string(),
                api_key: self.ai_ocr_api_key.trim().to_string(),
                model: self.ai_ocr_model.trim().to_string(),
                proxy: rustshot_platform::system_proxy_url(),
                ..AiVisionOcrConfig::default()
            },
        }
    }

    /// 去掉首尾空白后的文件名前缀；留空时回退为 `RustShot`。
    pub fn file_name_prefix(&self) -> &str {
        if self.file_prefix.trim().is_empty() {
            "RustShot"
        } else {
            self.file_prefix.trim()
        }
    }

    /// 按当前命名格式生成文件名时间戳（秒级 Unix 或本地日期时间）。
    pub fn save_timestamp(&self) -> String {
        if self.save_name_format == "timestamp" {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs().to_string())
                .unwrap_or_else(|_| "0".into())
        } else {
            local_datetime_stamp()
        }
    }

    /// 按当前命名格式生成自动保存截图的文件名（不含目录）。
    pub fn format_auto_save_filename(&self) -> String {
        format!("{}_{}.png", self.file_name_prefix(), self.save_timestamp())
    }
    /// 计算当前配置对应的开机自启模式。
    pub fn effective_auto_start_mode(&self) -> AutoStartMode {
        resolve_auto_start_mode(self.auto_start, self.run_as_admin)
    }
}

/// 根据开关状态推导平台开机自启模式。
pub const fn resolve_auto_start_mode(enabled: bool, run_as_admin: bool) -> AutoStartMode {
    if !enabled {
        AutoStartMode::Disabled
    } else if run_as_admin {
        AutoStartMode::Elevated
    } else {
        AutoStartMode::Standard
    }
}

/// 按双轨策略同步当前平台开机自启设置，返回本次登记的可执行文件路径（关闭时为空串）。
pub fn apply_auto_start(enabled: bool, run_as_admin: bool) -> std::io::Result<String> {
    let mode = resolve_auto_start_mode(enabled, run_as_admin);
    set_auto_start(mode)?;
    if enabled {
        Ok(std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default())
    } else {
        Ok(String::new())
    }
}

/// 启动期自动校准自启项：便携版换目录时自动接管，老版本注册表自启项自动迁移为 `.lnk` 或计划任务。
pub fn sync_auto_start_on_launch(cfg: &mut AppConfig) {
    if !cfg.auto_start {
        return;
    }
    let mode = cfg.effective_auto_start_mode();
    if mode == AutoStartMode::Elevated && !is_builtin_admin_account() && !is_process_elevated() {
        // 未处于提权状态时不覆写，避免误删高权限计划任务或反复报错。
        return;
    }
    if !auto_start_needs_sync(mode, &cfg.auto_start_exe) {
        return;
    }
    match apply_auto_start(true, cfg.run_as_admin) {
        Ok(exe_path) => {
            if cfg.auto_start_exe != exe_path {
                cfg.auto_start_exe = exe_path.clone();
                match AppConfig::update(|disk| disk.auto_start_exe = exe_path) {
                    Ok(updated) => *cfg = updated,
                    Err(err) => {
                        tracing::warn!("failed to persist auto_start_exe after launch sync: {err}");
                    }
                }
            }
        }
        Err(err) => {
            tracing::warn!("failed to sync auto-start on launch: {err}");
        }
    }
}

fn default_save_dir() -> PathBuf {
    // 首次生成配置时落盘系统图片目录；旧配置里的 save_dir 保持不变。
    AppConfig::default_screenshot_dir()
}

fn resolve_output_dir(raw: &str, default: fn() -> PathBuf) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        default()
    } else {
        PathBuf::from(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, ConfigPatch};

    #[test]
    fn output_dirs_fall_back_to_system_dirs_when_empty() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.record_output_dir(), AppConfig::default_record_dir());

        let mut cfg = AppConfig {
            save_dir: "  ".into(),
            ..AppConfig::default()
        };
        assert_eq!(
            cfg.screenshot_output_dir(),
            AppConfig::default_screenshot_dir()
        );
        cfg.save_dir = r"D:\Shots".into();
        cfg.record_save_dir = r"D:\Recordings".into();
        assert_eq!(
            cfg.screenshot_output_dir(),
            std::path::PathBuf::from(r"D:\Shots")
        );
        assert_eq!(
            cfg.record_output_dir(),
            std::path::PathBuf::from(r"D:\Recordings")
        );
    }

    #[test]
    fn config_patch_merges_into_latest_disk_config() {
        let path = std::env::temp_dir().join(format!(
            "rustshot_config_test_{}_{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let base = AppConfig::default();
        let next = AppConfig {
            save_dir: r"D:\Shots".into(),
            auto_check_update: false,
            ..base.clone()
        };
        let patch = ConfigPatch::diff(base.clone(), next);
        let updated = AppConfig::update_at(&path, |disk| {
            disk.hotkey_capture = "F9".into();
            patch.apply_to(disk);
        })
        .unwrap();
        assert_eq!(updated.save_dir, r"D:\Shots");
        assert!(!updated.auto_check_update);
        assert_eq!(updated.hotkey_capture, "F9");
        assert_eq!(updated.record_fps, base.record_fps);

        let replaced = AppConfig::update_at(&path, |disk| {
            ConfigPatch::replace(AppConfig::default()).apply_to(disk);
        })
        .unwrap();
        assert_eq!(replaced.hotkey_capture, base.hotkey_capture);
        assert_eq!(replaced.save_dir, base.save_dir);
        let _ = std::fs::remove_file(&path);
    }
}
