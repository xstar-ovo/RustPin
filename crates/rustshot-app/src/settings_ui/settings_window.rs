//! 设置中心主窗口（`SettingsWindow`）创建与回调绑定模块。

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;

use rustshot_ocr::{
    detect_local_ocr_paths, model_download_urls, AiApiProtocol, AiVisionOcrConfig,
    AiVisionOcrEngine,
};
use rustshot_platform::{
    format_hotkey, format_hotkey_display, format_hotkey_with_meta, format_mouse_hotkey,
    format_system_hotkey, is_builtin_admin_account, is_process_elevated, pick_file_dialog,
    pick_folder_dialog, save_file_dialog, spawn_elevated, start_hotkey_capture,
    write_text_to_clipboard, HotkeyCaptureEvent, WindowHandle,
};
use slint::{Color, ComponentHandle};
use tracing::warn;

use crate::app_events::AppEvent;
use crate::config::{
    apply_auto_start, find_shortcut_conflict, reset_global_shortcuts, reset_system_shortcuts,
    set_shortcut_value, shortcut_meta, AppConfig, DataDirSwitchOutcome,
};
use crate::theme::ThemeMode;
use crate::updater::{
    cached_available_update, check_latest_release, download_and_install,
    sync_cached_from_check_result, AvailableUpdate,
};

use super::history_host::{bind_history_callbacks, sync_history_page_for_win};
use super::settings_helpers::{
    apply_config_to_ui, apply_settings_window_position, format_bytes_mb, open_folder, open_url,
    os_env_badge_and_copy_text, pp_ocr_status_summary, read_settings_window_pos,
    should_skip_pos_save, slint_key_to_vk, sync_macos_permissions_to_ui, sync_shortcuts_to_ui,
    sync_startup_status_to_ui,
};
use super::{
    controller_bus, request_save, request_save_replace, reset_save_baseline, send_ui_cmd,
    ControllerMsg, SettingsWindow, UiCmd, DETECT_OCR_BUSY, HISTORY_OPEN, ISSUES_URL, IS_OPEN,
    PP_OCR_DOWNLOADING, RECORDING_HOTKEY, RELEASES_URL, REPO_URL, SLINT_CTX, UPDATE_BUSY,
};

pub(super) fn ensure_settings_window(
    initial_cfg: AppConfig,
    initial_tab: i32,
) -> Result<SettingsWindow, String> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Ok(w);
    }

    let win = SettingsWindow::new().map_err(|e| format!("创建 SettingsWindow 失败: {e}"))?;
    win.set_active_tab(initial_tab);
    apply_config_to_ui(&win, &initial_cfg);
    let initial_saved_pos = initial_cfg.settings_window_pos;
    let initial_applied = apply_settings_window_position(&win, initial_saved_pos, false);

    reset_save_baseline(&initial_cfg);
    let (state, reset_confirm) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut().expect("SLINT_CTX initialized");
        *ctx.state.borrow_mut() = initial_cfg;
        ctx.win = Some(win.as_weak());
        ctx.settings_visible = true;
        ctx.settings_unchanged_pos =
            initial_applied.and_then(|(pos, fallback)| fallback.then_some(pos));
        (ctx.state.clone(), ctx.reset_confirm.clone())
    });

    // 点击关闭按钮仅隐藏窗口，保持唯一 Slint 线程存活，避免二次打开触发跨线程初始化错误。
    {
        let reset_flag = reset_confirm.clone();
        let win_weak = win.as_weak();
        let thumb_cache = SLINT_CTX.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|ctx| ctx.history_thumb_cache.clone())
        });
        win.window().on_close_requested(move || {
            IS_OPEN.store(false, Ordering::SeqCst);
            HISTORY_OPEN.store(false, Ordering::SeqCst);
            stop_hotkey_recording_state();
            *reset_flag.borrow_mut() = false;
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
                let current_pos = read_settings_window_pos(&w);
                let persist_pos = SLINT_CTX.with(|slot| {
                    let mut borrow = slot.borrow_mut();
                    let ctx = borrow.as_mut()?;
                    ctx.settings_visible = false;
                    let pos = current_pos?;
                    if should_skip_pos_save(pos, ctx.settings_unchanged_pos) {
                        return None;
                    }
                    ctx.settings_unchanged_pos = None;
                    ctx.state.borrow_mut().settings_window_pos = Some(pos);
                    Some(pos)
                });
                if let Some(pos) = persist_pos {
                    controller_bus::send(ControllerMsg::SaveSettingsWindowPos(Some(pos)));
                }
                w.set_history_clear_confirm_open(false);
                w.set_history_filter_popover_open(false);
            } else {
                SLINT_CTX.with(|slot| {
                    if let Some(ctx) = slot.borrow_mut().as_mut() {
                        ctx.settings_visible = false;
                    }
                });
            }
            if let Some(cache) = &thumb_cache {
                cache.borrow_mut().clear();
            }
            crate::memory::reclaim_after_transient_close();
            slint::CloseRequestResponse::HideWindow
        });
    }

    // 绑定历史记录页回调（与设置中心统一宿主，不再单独创建 HistoryWindow）
    bind_history_callbacks(&win);
    if initial_tab == 4 {
        HISTORY_OPEN.store(true, Ordering::SeqCst);
        sync_history_page_for_win(&win, true);
    }

    // bool 配置变更
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_config_bool_changed(move |key, val| {
            let mut notice_msg: Option<&str> = None;
            {
                let mut cfg = st.borrow_mut();
                match key.as_str() {
                    "auto_start" => {
                        let needs_admin_now = val
                            && cfg.run_as_admin
                            && !is_builtin_admin_account()
                            && !is_process_elevated();
                        if needs_admin_now {
                            if let Some(w) = win_weak.upgrade() {
                                sync_startup_status_to_ui(&w, &cfg);
                                w.set_notice_text(
                                    "当前未处于管理员权限，请先重新开启「以管理员身份运行」".into(),
                                );
                                w.set_notice_is_error(true);
                            }
                            return;
                        }
                        match apply_auto_start(val, cfg.run_as_admin) {
                            Ok(exe_path) => {
                                cfg.auto_start = val;
                                cfg.auto_start_exe = exe_path;
                                if let Some(w) = win_weak.upgrade() {
                                    sync_startup_status_to_ui(&w, &cfg);
                                }
                            }
                            Err(err) => {
                                warn!("apply_auto_start failed: {err}");
                                if let Some(w) = win_weak.upgrade() {
                                    sync_startup_status_to_ui(&w, &cfg);
                                    w.set_notice_text(format!("设置开机自启失败：{err}").into());
                                    w.set_notice_is_error(true);
                                }
                                return;
                            }
                        }
                    }
                    "run_as_admin" => {
                        if is_builtin_admin_account() {
                            if let Some(w) = win_weak.upgrade() {
                                sync_startup_status_to_ui(&w, &cfg);
                                w.set_notice_text(
                                    "当前为内置 Administrator 账户，默认始终以管理员身份运行"
                                        .into(),
                                );
                                w.set_notice_is_error(false);
                            }
                            return;
                        }
                        if val {
                            if is_process_elevated() {
                                if cfg.auto_start {
                                    match apply_auto_start(true, true) {
                                        Ok(exe_path) => cfg.auto_start_exe = exe_path,
                                        Err(err) => {
                                            warn!("switch to elevated auto_start failed: {err}");
                                            if let Some(w) = win_weak.upgrade() {
                                                sync_startup_status_to_ui(&w, &cfg);
                                                w.set_notice_text(
                                                    format!("切换管理员自启失败：{err}").into(),
                                                );
                                                w.set_notice_is_error(true);
                                            }
                                            return;
                                        }
                                    }
                                }
                                cfg.run_as_admin = true;
                                if let Some(w) = win_weak.upgrade() {
                                    sync_startup_status_to_ui(&w, &cfg);
                                }
                            } else {
                                // 先释放 RefCell 借用再调用可能触发 UAC 模态对话框的 ShellExecuteExW。
                                drop(cfg);
                                match spawn_elevated(
                                    "--relaunch --open-settings --apply-admin --no-elevate",
                                ) {
                                    Ok(true) => {
                                        if let Some(w) = win_weak.upgrade() {
                                            w.set_notice_text("正在以管理员身份重启…".into());
                                            w.set_notice_is_error(false);
                                        }
                                        controller_bus::send(ControllerMsg::AppEvent(
                                            AppEvent::Exit,
                                        ));
                                    }
                                    Ok(false) => {
                                        let cfg = st.borrow();
                                        if let Some(w) = win_weak.upgrade() {
                                            sync_startup_status_to_ui(&w, &cfg);
                                            w.set_notice_text("已取消管理员权限授权".into());
                                            w.set_notice_is_error(false);
                                        }
                                    }
                                    Err(err) => {
                                        warn!("spawn_elevated failed: {err}");
                                        let cfg = st.borrow();
                                        if let Some(w) = win_weak.upgrade() {
                                            sync_startup_status_to_ui(&w, &cfg);
                                            w.set_notice_text(
                                                format!("请求管理员权限失败：{err}").into(),
                                            );
                                            w.set_notice_is_error(true);
                                        }
                                    }
                                }
                                return;
                            }
                        } else {
                            if cfg.auto_start {
                                match apply_auto_start(true, false) {
                                    Ok(exe_path) => cfg.auto_start_exe = exe_path,
                                    Err(err) => {
                                        warn!("switch to standard auto_start failed: {err}");
                                        if let Some(w) = win_weak.upgrade() {
                                            sync_startup_status_to_ui(&w, &cfg);
                                            w.set_notice_text(
                                                format!("切换普通自启失败：{err}").into(),
                                            );
                                            w.set_notice_is_error(true);
                                        }
                                        return;
                                    }
                                }
                            }
                            cfg.run_as_admin = false;
                            if let Some(w) = win_weak.upgrade() {
                                sync_startup_status_to_ui(&w, &cfg);
                            }
                            notice_msg = Some("已关闭，下次启动恢复普通权限");
                        }
                    }
                    "notify_on_startup" => cfg.notify_on_startup = val,
                    "show_shortcut_guide" => cfg.show_shortcut_guide = val,
                    "auto_save" => cfg.auto_save = val,
                    "ocr_fallback_windows" => cfg.ocr_fallback_windows = val,
                    _ => return,
                }
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned);
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_notice_text(notice_msg.unwrap_or("已保存").into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 下拉/索引配置变更
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_config_index_changed(move |key, idx| {
            let mut cfg = st.borrow_mut();
            match key.as_str() {
                "theme_mode" => {
                    cfg.theme_mode = match idx {
                        1 => "light",
                        2 => "dark",
                        _ => "system",
                    }
                    .into();
                    if let Some(w) = win_weak.upgrade() {
                        w.set_dark_mode(ThemeMode::from_key(&cfg.theme_mode).prefers_dark());
                    }
                }
                "save_name_format" => {
                    cfg.save_name_format = if idx == 1 { "timestamp" } else { "datetime" }.into();
                }
                "ocr_engine" => {
                    cfg.ocr_engine = match idx {
                        1 => "windows",
                        2 => "pp_ocr",
                        3 => "ai",
                        _ => "local",
                    }
                    .into();
                }
                "pp_ocr_model_size" => {
                    cfg.pp_ocr_model_size = if idx == 1 { "small" } else { "tiny" }.into();
                    if let Some(w) = win_weak.upgrade() {
                        w.set_pp_ocr_models_dir(
                            AppConfig::pp_ocr_models_dir(&cfg.pp_ocr_model_size)
                                .to_string_lossy()
                                .into_owned()
                                .into(),
                        );
                        if !PP_OCR_DOWNLOADING.load(Ordering::SeqCst) {
                            let (status, ready) = pp_ocr_status_summary(&cfg.pp_ocr_model_size);
                            w.set_pp_ocr_status(status.into());
                            w.set_pp_ocr_ready(ready);
                        }
                    }
                }
                "ai_protocol" => {
                    cfg.ai_ocr_protocol = match idx {
                        1 => "ollama",
                        2 => "anthropic",
                        _ => "openai",
                    }
                    .into();
                }
                "update_interval" => {
                    cfg.update_check_interval = match idx {
                        1 => "weekly",
                        2 => "manual",
                        _ => "daily",
                    }
                    .into();
                    cfg.auto_check_update = idx != 2;
                }
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
        });
    }

    // 历史记录保留天数（1-999 天）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_history_retention_days_changed(move |val| {
            let current = st.borrow().history_retention_days;
            let Ok(parsed) = val.trim().parse::<u32>() else {
                if let Some(w) = win_weak.upgrade() {
                    w.set_history_retention_days_text(current.to_string().into());
                }
                return;
            };
            let days = parsed.clamp(
                crate::history::MIN_RETENTION_DAYS,
                crate::history::MAX_RETENTION_DAYS,
            );
            if days != current {
                {
                    let mut cfg = st.borrow_mut();
                    cfg.history_retention_days = days;
                    let cloned = cfg.clone();
                    drop(cfg);
                    request_save(cloned);
                }
                if let Some(w) = win_weak.upgrade() {
                    w.set_history_retention_days_text(days.to_string().into());
                    sync_history_page_for_win(&w, true);
                }
            } else if let Some(w) = win_weak.upgrade() {
                w.set_history_retention_days_text(days.to_string().into());
            }
        });
    }

    // 文本配置变更
    {
        let st = state.clone();
        win.on_config_string_changed(move |key, val| {
            let mut cfg = st.borrow_mut();
            match key.as_str() {
                "file_prefix" => cfg.file_prefix = val.to_string(),
                "save_dir" => cfg.save_dir = val.trim().to_string(),
                "record_save_dir" => cfg.record_save_dir = val.trim().to_string(),
                "local_ocr_exe" => cfg.local_ocr_exe = val.trim().to_string(),
                "local_ocr_dir" => cfg.local_ocr_dir = val.trim().to_string(),
                "ai_endpoint" => cfg.ai_ocr_endpoint = val.to_string(),
                "ai_model" => cfg.ai_ocr_model = val.to_string(),
                "ai_api_key" => cfg.ai_ocr_api_key = val.to_string(),
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
        });
    }

    // 快捷键录制（支持键盘组合、功能键、鼠标中键/侧键/宏键）/ 清空 / 恢复当前页默认
    {
        let win_weak = win.as_weak();
        win.on_start_hotkey_record(move |target| {
            RECORDING_HOTKEY.store(true, Ordering::SeqCst);
            let guard = start_hotkey_capture(|ev| {
                send_ui_cmd(UiCmd::HotkeyCaptured(ev));
            });
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.hotkey_capture_guard = Some(guard);
                }
            });
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target(target);
                w.set_notice_text("".into());
                w.set_notice_is_error(false);
            }
        });
    }
    {
        let win_weak = win.as_weak();
        win.on_cancel_hotkey_record(move || {
            stop_hotkey_recording_state();
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_clear_hotkey(move |target| {
            let mut cfg = st.borrow_mut();
            if !set_shortcut_value(&mut cfg, target.as_str(), String::new()) {
                return;
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                sync_shortcuts_to_ui(&w, &cloned);
                w.set_notice_text("已清空快捷键".into());
                w.set_notice_is_error(false);
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_hotkey_key_captured(move |key_text, ctrl, alt, shift| {
            // Windows 平台由 Raw Input 统一接管键盘与鼠标录制，此处仅作为非 Windows 兜底。
            if cfg!(target_os = "windows") {
                return;
            }
            let Some(vk) = slint_key_to_vk(key_text.as_str()) else {
                return;
            };
            if let Some(w) = win_weak.upgrade() {
                apply_captured_hotkey_event(
                    &w,
                    &st,
                    HotkeyCaptureEvent::Key {
                        vk: vk as u16,
                        ctrl,
                        alt,
                        shift,
                        meta: false,
                    },
                );
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_reset_shortcuts_tab(move |tab_idx| {
            stop_hotkey_recording_state();
            let mut cfg = st.borrow_mut();
            let label = if tab_idx == 1 {
                reset_system_shortcuts(&mut cfg);
                "已恢复系统快捷键默认设置"
            } else {
                reset_global_shortcuts(&mut cfg);
                "已恢复全局快捷键默认设置"
            };
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
                sync_shortcuts_to_ui(&w, &cloned);
                w.set_notice_text(label.into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 数据目录修改
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_data_dir(move || {
            let current = st.borrow().clone();
            if let Some(picked) =
                pick_folder_dialog(WindowHandle::NONE, "选择 RustShot 配置与数据目录", None)
            {
                match AppConfig::change_data_dir(&current, Some(&picked)) {
                    Ok(DataDirSwitchOutcome::Unchanged) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text("当前已使用该配置目录".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Ok(DataDirSwitchOutcome::Migrated(loaded))
                    | Ok(DataDirSwitchOutcome::SwitchedExisting(loaded)) => {
                        *st.borrow_mut() = loaded.clone();
                        request_save_replace(loaded.clone());
                        if let Some(w) = win_weak.upgrade() {
                            apply_config_to_ui(&w, &loaded);
                            w.set_notice_text("配置与数据目录已更新".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(err.into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }

    // 导入 / 导出配置
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_export_config(move || {
            let current = st.borrow().clone();
            if let Some(path) = save_file_dialog(
                WindowHandle::NONE,
                "导出 RustShot 配置",
                "TOML 配置文件 (*.toml)\0*.toml\0所有文件 (*.*)\0*.*\0\0",
                "toml",
                "rustshot-config.toml",
                None,
            ) {
                match std::fs::write(&path, current.to_toml_string()) {
                    Ok(()) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text("配置已导出".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(format!("导出失败: {err}").into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_import_config(move || {
            if let Some(path) = pick_file_dialog(
                WindowHandle::NONE,
                "导入 RustShot 配置",
                "TOML 配置文件 (*.toml)\0*.toml\0所有文件 (*.*)\0*.*\0\0",
                None,
            ) {
                match std::fs::read_to_string(&path) {
                    Ok(content) => {
                        let loaded = AppConfig::from_toml_str(&content);
                        *st.borrow_mut() = loaded.clone();
                        request_save_replace(loaded.clone());
                        if let Some(w) = win_weak.upgrade() {
                            apply_config_to_ui(&w, &loaded);
                            w.set_notice_text("配置已导入并生效".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(format!("导入失败: {err}").into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }

    // 日志 / 保存目录 / 复制环境与版本信息
    win.on_open_data_dir(|| {
        open_folder(&AppConfig::app_data_dir());
    });
    win.on_open_logs_dir(|| {
        open_folder(&crate::logging::logs_dir());
    });
    {
        let win_weak = win.as_weak();
        win.on_copy_env_info(move || {
            let (_, copy_text) = os_env_badge_and_copy_text();
            match write_text_to_clipboard(&copy_text) {
                Ok(()) => {
                    if let Some(w) = win_weak.upgrade() {
                        w.set_notice_text("已复制环境与版本信息".into());
                        w.set_notice_is_error(false);
                    }
                }
                Err(err) => {
                    if let Some(w) = win_weak.upgrade() {
                        w.set_notice_text(format!("复制失败: {err}").into());
                        w.set_notice_is_error(true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        win.on_open_save_dir(move || {
            let raw = st.borrow().save_dir.trim().to_string();
            if raw.is_empty() {
                return;
            }
            open_folder(&PathBuf::from(raw));
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_save_dir(move || {
            if let Some(picked) = pick_folder_dialog(WindowHandle::NONE, "选择截图保存目录", None)
            {
                let mut cfg = st.borrow_mut();
                cfg.save_dir = picked.to_string_lossy().into_owned();
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                if let Some(w) = win_weak.upgrade() {
                    w.set_save_dir(cloned.save_dir.into());
                }
            }
        });
    }
    {
        let st = state.clone();
        win.on_open_record_save_dir(move || {
            let raw = st.borrow().record_save_dir.trim().to_string();
            let dir = if raw.is_empty() {
                AppConfig::default_record_dir()
            } else {
                PathBuf::from(raw)
            };
            open_folder(&dir);
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_record_save_dir(move || {
            if let Some(picked) = pick_folder_dialog(WindowHandle::NONE, "选择录屏保存目录", None)
            {
                let mut cfg = st.borrow_mut();
                cfg.record_save_dir = picked.to_string_lossy().into_owned();
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                if let Some(w) = win_weak.upgrade() {
                    w.set_record_save_dir(cloned.record_save_dir.into());
                }
            }
        });
    }

    // OCR 自动检测路径 & 路径管理
    {
        let win_weak = win.as_weak();
        win.on_detect_local_ocr(move || {
            if DETECT_OCR_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_local_ocr_detecting(true);
            }
            thread::spawn(move || {
                let detected = detect_local_ocr_paths();
                send_ui_cmd(UiCmd::LocalOcrDetected(detected));
            });
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_ocr_path(move |kind| {
            let picked = match kind.as_str() {
                "dir" => pick_folder_dialog(WindowHandle::NONE, "选择本地 OCR 模型目录", None),
                _ => pick_file_dialog(
                    WindowHandle::NONE,
                    "选择 OCR 可执行文件",
                    "可执行文件 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0",
                    None,
                ),
            };
            if let Some(path) = picked {
                let val = path.to_string_lossy().into_owned();
                let mut cfg = st.borrow_mut();
                match kind.as_str() {
                    "dir" => cfg.local_ocr_dir = val,
                    _ => cfg.local_ocr_exe = val,
                }
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                if let Some(w) = win_weak.upgrade() {
                    apply_config_to_ui(&w, &cloned);
                }
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_open_ocr_dir(move || {
            let raw = st.borrow().local_ocr_dir.trim().to_string();
            if raw.is_empty() {
                return;
            }
            let dir = PathBuf::from(raw);
            if dir.is_dir() {
                open_folder(&dir);
            } else if let Some(w) = win_weak.upgrade() {
                w.set_notice_text("目录不存在".into());
                w.set_notice_is_error(true);
            }
        });
    }

    // 离线 OCR 模型目录与下载
    {
        let st = state.clone();
        win.on_open_pp_ocr_models_dir(move || {
            let size = st.borrow().pp_ocr_model_size.clone();
            let dir = AppConfig::pp_ocr_models_dir(&size);
            open_folder(&dir);
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_download_pp_ocr(move || {
            if PP_OCR_DOWNLOADING.swap(true, Ordering::SeqCst) {
                return;
            }
            let size = if st.borrow().pp_ocr_model_size == "small" {
                "small".to_string()
            } else {
                "tiny".to_string()
            };
            let model_dir = AppConfig::pp_ocr_models_dir(&size);
            {
                let mut cfg = st.borrow_mut();
                cfg.pp_ocr_models = model_dir.to_string_lossy().into_owned();
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned);
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_pp_ocr_downloading(true);
                w.set_pp_ocr_ready(false);
                w.set_pp_ocr_models_dir(model_dir.to_string_lossy().into_owned().into());
                w.set_pp_ocr_status(format!("正在下载离线 OCR ({size}) 模型…").into());
            }
            thread::spawn(move || {
                let result = (|| -> Result<String, String> {
                    let parent = model_dir
                        .parent()
                        .ok_or_else(|| "模型目录没有有效的父目录".to_string())?
                        .to_path_buf();
                    std::fs::create_dir_all(&parent)
                        .map_err(|e| format!("创建模型目录失败：{e}"))?;
                    let stage = parent.join(format!(".ppocr-{}-download", std::process::id()));
                    if stage.exists() {
                        let _ = std::fs::remove_dir_all(&stage);
                    }
                    std::fs::create_dir_all(&stage)
                        .map_err(|e| format!("创建临时目录失败：{e}"))?;
                    for (name, url) in model_download_urls(&size) {
                        let temp = stage.join(format!("{name}.part"));
                        send_ui_cmd(UiCmd::PpOcrProgress(format!("正在下载 {name}…")));
                        crate::updater::download_url_to_file(
                            &url,
                            &temp,
                            512 * 1024 * 1024,
                            &mut |progress| {
                                let label = match progress.total {
                                    Some(total) => format!(
                                        "正在下载 {name}：{}%",
                                        (progress.received.saturating_mul(100) / total.max(1))
                                            .min(100)
                                    ),
                                    None => format!(
                                        "正在下载 {name}：{}",
                                        format_bytes_mb(progress.received)
                                    ),
                                };
                                send_ui_cmd(UiCmd::PpOcrProgress(label));
                            },
                        )?;
                        let final_name = stage.join(name);
                        std::fs::rename(&temp, &final_name)
                            .map_err(|e| format!("保存模型文件 {name} 失败：{e}"))?;
                    }
                    let backup = parent.join(format!(".ppocr-{}-old", std::process::id()));
                    if backup.exists() {
                        let _ = std::fs::remove_dir_all(&backup);
                    }
                    if model_dir.exists() {
                        std::fs::rename(&model_dir, &backup)
                            .map_err(|e| format!("替换旧模型失败：{e}"))?;
                    }
                    std::fs::rename(&stage, &model_dir)
                        .map_err(|e| format!("安装新模型失败：{e}"))?;
                    let _ = std::fs::remove_dir_all(&backup);
                    Ok(model_dir.to_string_lossy().into_owned())
                })();
                send_ui_cmd(UiCmd::PpOcrDone(result));
            });
        });
    }

    // AI OCR 连接测试
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_test_ai_ocr(move || {
            let ai_cfg = {
                let c = st.borrow();
                AiVisionOcrConfig {
                    protocol: AiApiProtocol::from_key(&c.ai_ocr_protocol),
                    endpoint: c.ai_ocr_endpoint.trim().to_string(),
                    api_key: c.ai_ocr_api_key.trim().to_string(),
                    model: c.ai_ocr_model.trim().to_string(),
                    proxy: rustshot_platform::system_proxy_url(),
                    ..AiVisionOcrConfig::default()
                }
            };
            if let Some(w) = win_weak.upgrade() {
                w.set_ai_test_busy(true);
                w.set_ai_test_status("正在测试连接…".into());
            }
            thread::spawn(move || {
                let engine = AiVisionOcrEngine::new(ai_cfg);
                let res = engine
                    .test_connection()
                    .map(|_| "连接成功".to_string())
                    .map_err(|e| format!("失败: {e}"));
                send_ui_cmd(UiCmd::AiTestDone(res));
            });
        });
    }

    // 恢复默认设置（二次确认）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        let confirm = reset_confirm.clone();
        win.on_reset_defaults_clicked(move || {
            let mut flag = confirm.borrow_mut();
            if !*flag {
                *flag = true;
                if let Some(w) = win_weak.upgrade() {
                    w.set_reset_confirming(true);
                }
                return;
            }
            *flag = false;
            let had_auto_start = st.borrow().auto_start;
            let defaults = AppConfig::default();
            if had_auto_start {
                if let Err(err) = apply_auto_start(false, false) {
                    warn!("failed to clear auto-start while resetting defaults: {err}");
                }
            }
            *st.borrow_mut() = defaults.clone();
            request_save_replace(defaults.clone());
            // 记录点击恢复默认时的窗口位置：若用户未再手动拖动就关闭，不覆写已清空的默认居中设置。
            let pos_on_reset = win_weak
                .upgrade()
                .and_then(|w| read_settings_window_pos(&w));
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.settings_unchanged_pos = pos_on_reset;
                }
            });
            controller_bus::send(ControllerMsg::SaveSettingsWindowPos(None));
            if let Some(w) = win_weak.upgrade() {
                w.set_reset_confirming(false);
                apply_config_to_ui(&w, &defaults);
                w.set_notice_text("已恢复所有默认设置".into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 卸载应用（二次确认后执行）
    {
        let win_weak = win.as_weak();
        win.on_confirm_uninstall(move || {
            let Some(w) = win_weak.upgrade() else {
                return;
            };
            if w.get_uninstall_busy() {
                return;
            }
            w.set_uninstall_busy(true);
            w.set_notice_text("正在卸载 RustShot…".into());
            w.set_notice_is_error(false);
            thread::spawn(move || {
                let result = crate::uninstall::uninstall_all();
                if result.is_err() {
                    crate::logging::resume_file_logging();
                } else {
                    controller_bus::send(ControllerMsg::AppEvent(AppEvent::Uninstall));
                }
                send_ui_cmd(UiCmd::UninstallDone(result));
            });
        });
    }

    // 检查更新 / 下载并安装更新
    {
        let win_weak = win.as_weak();
        win.on_check_update_clicked(move || {
            if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            if let Some(AvailableUpdate { latest, .. }) = cached_available_update() {
                if let Some(w) = win_weak.upgrade() {
                    w.set_update_busy(true);
                    w.set_update_downloading(true);
                    w.set_update_progress(0.0);
                    w.set_update_progress_text("准备下载…".into());
                    w.set_update_button_label("正在更新…".into());
                    w.set_update_status_text(format!("正在下载 {latest}…").into());
                    w.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
                }
                thread::spawn(move || {
                    let res = download_and_install(&latest, &mut |progress| {
                        send_ui_cmd(UiCmd::UpdateDownloadProgress(progress));
                    });
                    send_ui_cmd(UiCmd::UpdateInstallDone(res));
                });
                return;
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_update_busy(true);
                w.set_update_downloading(false);
                w.set_update_button_label("检查中…".into());
                w.set_update_status_text("正在查询最新版本…".into());
            }
            thread::spawn(move || {
                let check = check_latest_release();
                sync_cached_from_check_result(&check.result);
                send_ui_cmd(UiCmd::UpdateChecked(check.result));
            });
        });
    }

    // macOS 权限面板
    {
        let win_weak = win.as_weak();
        win.on_refresh_permissions(move || {
            if let Some(w) = win_weak.upgrade() {
                sync_macos_permissions_to_ui(&w);
            }
        });
    }
    win.on_open_permission_settings(|kind| {
        rustshot_platform::open_privacy_settings(kind.as_str());
    });
    {
        let win_weak = win.as_weak();
        win.on_request_microphone_permission(move || {
            rustshot_platform::request_microphone_permission();
            if let Some(w) = win_weak.upgrade() {
                sync_macos_permissions_to_ui(&w);
            }
        });
    }

    // 外部链接
    win.on_open_external_link(|kind| match kind.as_str() {
        "issues" => open_url(ISSUES_URL),
        "releases" => open_url(RELEASES_URL),
        _ => open_url(REPO_URL),
    });

    if let Err(err) = win.show() {
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.settings_visible = false;
            }
        });
        return Err(format!("显示 SettingsWindow 失败: {err}"));
    }
    Ok(win)
}

/// 停止当前快捷键录制状态并立即释放 Raw Input 捕获监听。
pub(super) fn stop_hotkey_recording_state() {
    RECORDING_HOTKEY.store(false, Ordering::SeqCst);
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.hotkey_capture_guard = None;
        }
    });
}

/// 处理录制期间捕获到的键盘或鼠标事件，完成合法性分级校验、冲突检测与持久化保存。
pub(super) fn apply_captured_hotkey_event(
    win: &SettingsWindow,
    state: &std::rc::Rc<std::cell::RefCell<AppConfig>>,
    event: HotkeyCaptureEvent,
) {
    if !RECORDING_HOTKEY.load(Ordering::SeqCst) {
        return;
    }
    let target = win.get_recording_target().to_string();
    if target.is_empty() {
        stop_hotkey_recording_state();
        return;
    }
    let Some(meta) = shortcut_meta(&target) else {
        stop_hotkey_recording_state();
        win.set_recording_target("".into());
        return;
    };

    let combo = match event {
        HotkeyCaptureEvent::Cancel => {
            stop_hotkey_recording_state();
            win.set_recording_target("".into());
            return;
        }
        HotkeyCaptureEvent::Clear => {
            stop_hotkey_recording_state();
            let mut cfg = state.borrow_mut();
            if set_shortcut_value(&mut cfg, &target, String::new()) {
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                win.set_recording_target("".into());
                sync_shortcuts_to_ui(win, &cloned);
                win.set_notice_text("已清空快捷键".into());
                win.set_notice_is_error(false);
            } else {
                win.set_recording_target("".into());
            }
            return;
        }
        HotkeyCaptureEvent::Mouse {
            button,
            ctrl,
            alt,
            shift,
        } => format_mouse_hotkey(ctrl, alt, shift, button),
        HotkeyCaptureEvent::Key {
            vk,
            ctrl,
            alt,
            shift,
            meta: meta_key,
        } => {
            let formatted = if meta_key {
                format_hotkey_with_meta(ctrl, alt, shift, true, vk)
            } else if meta.scope.requires_global_safety() {
                format_hotkey(ctrl, alt, shift, vk)
            } else {
                format_system_hotkey(ctrl, alt, shift, vk)
            };
            let Some(spec) = formatted else {
                win.set_notice_text("需搭配 Ctrl/Alt/Shift/Cmd，或使用功能键 / 鼠标键".into());
                win.set_notice_is_error(true);
                return;
            };
            spec
        }
    };

    if let Some(conflict_label) = find_shortcut_conflict(&state.borrow(), &target, &combo) {
        win.set_notice_text(format!("与「{conflict_label}」冲突，请更换按键").into());
        win.set_notice_is_error(true);
        return;
    }

    stop_hotkey_recording_state();
    let mut cfg = state.borrow_mut();
    if !set_shortcut_value(&mut cfg, &target, combo.clone()) {
        return;
    }
    let cloned = cfg.clone();
    drop(cfg);
    request_save(cloned.clone());
    win.set_recording_target("".into());
    sync_shortcuts_to_ui(win, &cloned);
    let display = format_hotkey_display(&combo);
    win.set_notice_text(format!("已设置为 {display}").into());
    win.set_notice_is_error(false);
}
