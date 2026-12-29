//! 设置中心历史记录页宿主模块。
//!
//! 负责历史条目筛选、缩略图缓存、列表属性同步以及与 `SettingsWindow` 绑定的历史记录回调。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::Ordering;

use slint::{ComponentHandle, Model};
use tracing::error;

use crate::controller_bus::{self, ControllerMsg};

use super::{HistoryItem, SettingsWindow, HISTORY_OPEN, SLINT_CTX};

#[derive(Clone)]
struct HistoryCtxHandles {
    state: std::rc::Rc<RefCell<crate::config::AppConfig>>,
    store: std::rc::Rc<RefCell<crate::history::HistoryStore>>,
    category: std::rc::Rc<RefCell<crate::history::HistoryCategory>>,
    time_range: std::rc::Rc<RefCell<crate::history::HistoryTimeRange>>,
    search: std::rc::Rc<RefCell<String>>,
    filtered_ids: std::rc::Rc<RefCell<Vec<u64>>>,
    selected: std::rc::Rc<RefCell<Option<u64>>>,
    thumb_cache: std::rc::Rc<RefCell<HashMap<u64, slint::Image>>>,
    items_model: std::rc::Rc<slint::VecModel<HistoryItem>>,
    thumb_range: std::rc::Rc<RefCell<Option<(usize, usize)>>>,
}

const THUMB_CACHE_BUDGET_BYTES: usize = 32 * 1024 * 1024;
const INITIAL_THUMB_BATCH: usize = 24;

fn history_ctx_handles() -> Option<HistoryCtxHandles> {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        Some(HistoryCtxHandles {
            state: ctx.state.clone(),
            store: ctx.history_store.clone(),
            category: ctx.history_category.clone(),
            time_range: ctx.history_time_range.clone(),
            search: ctx.history_search.clone(),
            filtered_ids: ctx.history_filtered_ids.clone(),
            selected: ctx.history_selected.clone(),
            thumb_cache: ctx.history_thumb_cache.clone(),
            items_model: ctx.history_items_model.clone(),
            thumb_range: ctx.history_thumb_range.clone(),
        })
    })
}

fn history_payload_code(payload: crate::history::HistoryPayloadKind) -> i32 {
    match payload {
        crate::history::HistoryPayloadKind::Image => 0,
        crate::history::HistoryPayloadKind::Video => 1,
        crate::history::HistoryPayloadKind::Text => 2,
    }
}

fn history_entry_meta_text(entry: &crate::history::HistoryEntry) -> String {
    match entry.payload {
        crate::history::HistoryPayloadKind::Image => format!("{} × {}", entry.width, entry.height),
        crate::history::HistoryPayloadKind::Video => {
            if !entry.preview.is_empty() {
                entry.preview.clone()
            } else {
                format!("{} × {}", entry.width, entry.height)
            }
        }
        crate::history::HistoryPayloadKind::Text => {
            crate::history::extract_url_host(&entry.preview)
                .unwrap_or_else(|| format!("{} 字", entry.width))
        }
    }
}

fn history_entry_matches_query(
    entry: &crate::history::HistoryEntry,
    query_lower: &str,
    time_text: &str,
) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    entry.display_tag().to_lowercase().contains(query_lower)
        || entry.kind.to_lowercase().contains(query_lower)
        || entry.preview.to_lowercase().contains(query_lower)
        || time_text.to_lowercase().contains(query_lower)
        || entry
            .path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().to_lowercase().contains(query_lower))
}

fn history_entry_has_thumb_source(entry: &crate::history::HistoryEntry) -> bool {
    match entry.payload {
        crate::history::HistoryPayloadKind::Text => false,
        crate::history::HistoryPayloadKind::Video => entry.thumb_path.is_some(),
        crate::history::HistoryPayloadKind::Image => {
            entry.thumb_path.is_some() || entry.path.is_file()
        }
    }
}

fn load_history_thumb(entry: &crate::history::HistoryEntry) -> Option<slint::Image> {
    let source = entry.thumb_path.as_deref().or_else(|| {
        (entry.payload == crate::history::HistoryPayloadKind::Image).then_some(entry.path.as_path())
    })?;
    let frame = crate::history::HistoryStore::load_frame(source)?;
    Some(super::image_host::bgra_frame_to_slint_thumb(
        &frame, 320, 200,
    ))
}

fn slint_image_bytes(img: &slint::Image) -> usize {
    let size = img.size();
    size.width as usize * size.height as usize * 4
}

fn insert_thumb_cache(cache: &mut HashMap<u64, slint::Image>, id: u64, img: slint::Image) {
    let mut used: usize = cache.values().map(slint_image_bytes).sum();
    let incoming = slint_image_bytes(&img);
    while !cache.is_empty() && used + incoming > THUMB_CACHE_BUDGET_BYTES {
        let victim = cache
            .keys()
            .copied()
            .find(|k| *k != id)
            .or_else(|| cache.keys().next().copied());
        let Some(victim) = victim else {
            break;
        };
        if let Some(old) = cache.remove(&victim) {
            used = used.saturating_sub(slint_image_bytes(&old));
        }
    }
    cache.insert(id, img);
}

fn ensure_history_thumbs(h: &HistoryCtxHandles, start: usize, end: usize) {
    let len = h.items_model.row_count();
    if len == 0 {
        *h.thumb_range.borrow_mut() = None;
        return;
    }
    let start = start.min(len - 1);
    let end = end.min(len - 1);
    if start > end {
        return;
    }
    if let Some((prev_start, prev_end)) = h.thumb_range.borrow_mut().take() {
        for idx in prev_start..=prev_end.min(len - 1) {
            if idx < start || idx > end {
                if let Some(mut item) = h.items_model.row_data(idx) {
                    if item.thumb.size().width > 0 || item.thumb.size().height > 0 {
                        item.thumb = slint::Image::default();
                        h.items_model.set_row_data(idx, item);
                    }
                }
            }
        }
    }
    for idx in start..=end {
        let Some(id) = h.filtered_ids.borrow().get(idx).copied() else {
            continue;
        };
        let Some(mut item) = h.items_model.row_data(idx) else {
            continue;
        };
        if let Some(img) = h.thumb_cache.borrow().get(&id).cloned() {
            if item.thumb.size() != img.size() || !item.has_thumb {
                item.thumb = img;
                item.has_thumb = true;
                h.items_model.set_row_data(idx, item);
            }
            continue;
        }
        if !item.has_thumb {
            continue;
        }
        let entry = h
            .store
            .borrow()
            .entries()
            .iter()
            .find(|e| e.id == id)
            .cloned();
        let Some(entry) = entry else {
            continue;
        };
        match load_history_thumb(&entry) {
            Some(img) => {
                item.thumb = img.clone();
                item.has_thumb = true;
                h.items_model.set_row_data(idx, item);
                insert_thumb_cache(&mut h.thumb_cache.borrow_mut(), id, img);
            }
            None => {
                item.has_thumb = false;
                h.items_model.set_row_data(idx, item);
            }
        }
    }
    *h.thumb_range.borrow_mut() = Some((start, end));
}

fn sync_history_page(win: &SettingsWindow, h: &HistoryCtxHandles, reload_from_disk: bool) {
    let mut store = h.store.borrow_mut();
    let mut cache = h.thumb_cache.borrow_mut();
    if reload_from_disk {
        let retention_days = h.state.borrow().history_retention_days;
        let expected_root = crate::config::AppConfig::app_data_dir().join("history");
        if store.root() != expected_root {
            *store =
                crate::history::HistoryStore::open_with_retention(expected_root, retention_days);
            cache.clear();
        } else {
            store.set_retention_days(retention_days);
            store.reload();
        }
        let alive: std::collections::HashSet<u64> = store.entries().iter().map(|e| e.id).collect();
        cache.retain(|id, _| alive.contains(id));
    }

    let category = *h.category.borrow();
    let time_range = *h.time_range.borrow();
    let search_raw = h.search.borrow().clone();
    let query_lower = search_raw.trim().to_lowercase();
    let (now_secs, offset_secs) = crate::history::now_unix_and_offset();
    let total = store.entries().len();

    let mut filtered_ids = h.filtered_ids.borrow_mut();
    filtered_ids.clear();

    let mut tab_total = 0usize;
    let mut model = Vec::new();
    for entry in store.entries() {
        if entry.category != category {
            continue;
        }
        tab_total += 1;
        if !time_range.matches(entry.timestamp, now_secs, offset_secs) {
            continue;
        }
        let time_text = crate::history::format_entry_time(entry.timestamp, now_secs, offset_secs);
        if !history_entry_matches_query(entry, &query_lower, &time_text) {
            continue;
        }
        filtered_ids.push(entry.id);
        model.push(HistoryItem {
            id: entry.id.to_string().into(),
            payload: history_payload_code(entry.payload),
            kind: entry.display_tag().into(),
            time_text: time_text.into(),
            meta_text: history_entry_meta_text(entry).into(),
            preview_text: entry.preview.clone().into(),
            thumb: cache.get(&entry.id).cloned().unwrap_or_default(),
            has_thumb: history_entry_has_thumb_source(entry),
        });
    }

    let mut sel = h.selected.borrow_mut();
    let sel_pos = sel
        .and_then(|id| filtered_ids.iter().position(|&eid| eid == id))
        .or_else(|| (!filtered_ids.is_empty()).then_some(0));
    *sel = sel_pos.and_then(|p| filtered_ids.get(p).copied());
    let sel_idx = sel_pos.map_or(-1, |p| p as i32);

    let shown = filtered_ids.len();
    let count_text = if shown == tab_total {
        format!("共 {shown} 条")
    } else {
        format!("{shown} / {tab_total} 条")
    };
    let retention_days_text = store.retention_days().to_string();
    drop(cache);
    drop(store);
    let model_len = model.len();
    h.items_model.set_vec(model);
    win.set_history_items(slint::ModelRc::new(h.items_model.clone()));
    *h.thumb_range.borrow_mut() = None;
    if model_len > 0 {
        ensure_history_thumbs(h, 0, (INITIAL_THUMB_BATCH - 1).min(model_len - 1));
    }
    win.set_history_category_index(category as i32);
    win.set_history_time_range_index(time_range as i32);
    win.set_history_search_text(search_raw.into());
    win.set_history_selected_index(sel_idx);
    win.set_history_total_count(total as i32);
    win.set_history_clear_count(tab_total as i32);
    win.set_history_count_text(count_text.into());
    win.set_history_retention_days_text(retention_days_text.into());
}

pub(super) fn sync_history_page_for_win(win: &SettingsWindow, reload_from_disk: bool) {
    if let Some(h) = history_ctx_handles() {
        sync_history_page(win, &h, reload_from_disk);
    }
}

fn history_entry_at_index(h: &HistoryCtxHandles, idx: i32) -> Option<crate::history::HistoryEntry> {
    let id = (idx >= 0)
        .then(|| h.filtered_ids.borrow().get(idx as usize).copied())
        .flatten()?;
    *h.selected.borrow_mut() = Some(id);
    h.store
        .borrow()
        .entries()
        .iter()
        .find(|e| e.id == id)
        .cloned()
}

fn perform_history_pin(win: &SettingsWindow, entry: &crate::history::HistoryEntry) {
    match entry.payload {
        crate::history::HistoryPayloadKind::Image => {
            if let Some(frame) = crate::history::HistoryStore::load_frame(&entry.path) {
                controller_bus::send(ControllerMsg::HistoryPin(frame));
                win.set_notice_text("已重新贴图".into());
                win.set_notice_is_error(false);
            }
        }
        crate::history::HistoryPayloadKind::Text => {
            if let Some(text) = crate::history::HistoryStore::load_text(&entry.path) {
                controller_bus::send(ControllerMsg::HistoryPinText(text));
                win.set_notice_text("已贴图剪贴板文本".into());
                win.set_notice_is_error(false);
            }
        }
        crate::history::HistoryPayloadKind::Video => {}
    }
}

fn perform_history_copy(win: &SettingsWindow, entry: &crate::history::HistoryEntry) {
    match entry.payload {
        crate::history::HistoryPayloadKind::Image => {
            let Some(frame) = crate::history::HistoryStore::load_frame(&entry.path) else {
                return;
            };
            match rustshot_platform::write_image_to_clipboard(&frame) {
                Ok(()) => {
                    win.set_notice_text("已复制图片到剪贴板".into());
                    win.set_notice_is_error(false);
                }
                Err(err) => error!("failed to copy history image: {err}"),
            }
        }
        crate::history::HistoryPayloadKind::Video => {
            if crate::record_result::copy_file_to_clipboard(&entry.path) {
                win.set_notice_text("已复制视频文件到剪贴板".into());
                win.set_notice_is_error(false);
            } else {
                win.set_notice_text("复制视频文件失败".into());
                win.set_notice_is_error(true);
            }
        }
        crate::history::HistoryPayloadKind::Text => {
            let Some(text) = crate::history::HistoryStore::load_text(&entry.path) else {
                return;
            };
            match rustshot_platform::write_text_to_clipboard(&text) {
                Ok(()) => {
                    win.set_notice_text("已复制文本到剪贴板".into());
                    win.set_notice_is_error(false);
                }
                Err(err) => error!("failed to copy history text: {err}"),
            }
        }
    }
}

pub(super) fn bind_history_callbacks(win: &SettingsWindow) {
    let Some(h) = history_ctx_handles() else {
        return;
    };
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_tab_changed(move |tab| {
            let is_hist = tab == 4;
            HISTORY_OPEN.store(is_hist, Ordering::SeqCst);
            if let Some(w) = weak.upgrade() {
                w.set_history_clear_confirm_open(false);
                w.set_history_filter_popover_open(false);
                if is_hist {
                    sync_history_page(&w, &handles, true);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_category_changed(move |idx| {
            *handles.category.borrow_mut() = crate::history::HistoryCategory::from_index(idx);
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_time_range_changed(move |idx| {
            *handles.time_range.borrow_mut() = crate::history::HistoryTimeRange::from_index(idx);
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_search_changed(move |text| {
            *handles.search.borrow_mut() = text.to_string();
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_activate_item(move |idx| {
            let (Some(w), Some(entry)) = (weak.upgrade(), history_entry_at_index(&handles, idx))
            else {
                return;
            };
            match entry.payload {
                crate::history::HistoryPayloadKind::Image => perform_history_pin(&w, &entry),
                crate::history::HistoryPayloadKind::Video => {
                    crate::record_result::play_external(&entry.path);
                }
                crate::history::HistoryPayloadKind::Text => perform_history_copy(&w, &entry),
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_pin_item(move |idx| {
            if let (Some(w), Some(entry)) = (weak.upgrade(), history_entry_at_index(&handles, idx))
            {
                perform_history_pin(&w, &entry);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_copy_item(move |idx| {
            if let (Some(w), Some(entry)) = (weak.upgrade(), history_entry_at_index(&handles, idx))
            {
                perform_history_copy(&w, &entry);
            }
        });
    }
    {
        let handles = h.clone();
        win.on_history_save_item(move |idx| {
            let Some(entry) = history_entry_at_index(&handles, idx) else {
                return;
            };
            if entry.payload != crate::history::HistoryPayloadKind::Image {
                return;
            }
            let Some(frame) = crate::history::HistoryStore::load_frame(&entry.path) else {
                return;
            };
            if let Err(err) = rustshot_platform::save_png_with_dialog(
                rustshot_platform::WindowHandle::NONE,
                &frame,
            ) {
                error!("failed to save history image: {err}");
            }
        });
    }
    {
        let handles = h.clone();
        win.on_history_play_item(move |idx| {
            let Some(entry) = history_entry_at_index(&handles, idx) else {
                return;
            };
            if entry.payload == crate::history::HistoryPayloadKind::Video {
                crate::record_result::play_external(&entry.path);
            }
        });
    }
    {
        let handles = h.clone();
        win.on_history_reveal_item(move |idx| {
            let Some(entry) = history_entry_at_index(&handles, idx) else {
                return;
            };
            crate::record_result::reveal_in_explorer(&entry.path);
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_delete_item(move |idx| {
            let id_opt = (idx >= 0)
                .then(|| handles.filtered_ids.borrow().get(idx as usize).copied())
                .flatten();
            let Some(id) = id_opt else {
                return;
            };
            handles.store.borrow_mut().delete(id);
            handles.thumb_cache.borrow_mut().remove(&id);
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, false);
                w.set_notice_text("已删除该条记录".into());
                w.set_notice_is_error(false);
            }
        });
    }
    {
        let handles = h.clone();
        win.on_history_thumbnails_needed(move |first, last| {
            if first >= 0 && last >= first {
                ensure_history_thumbs(&handles, first as usize, last as usize);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_refresh_clicked(move || {
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, true);
                w.set_notice_text("已刷新历史列表".into());
                w.set_notice_is_error(false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h;
        win.on_history_confirm_clear_category(move || {
            let category = *handles.category.borrow();
            let notice = {
                let mut store = handles.store.borrow_mut();
                let removed = store.clear_category(category);
                let alive: std::collections::HashSet<u64> =
                    store.entries().iter().map(|e| e.id).collect();
                handles
                    .thumb_cache
                    .borrow_mut()
                    .retain(|id, _| alive.contains(id));
                match category {
                    crate::history::HistoryCategory::Screenshot => {
                        format!("已清空 {removed} 条截图记录")
                    }
                    crate::history::HistoryCategory::Recording => {
                        format!("已清空 {removed} 条录屏记录")
                    }
                    crate::history::HistoryCategory::Pin => {
                        format!("已清空 {removed} 条贴图记录")
                    }
                    crate::history::HistoryCategory::Clipboard => {
                        format!("已清空 {removed} 条剪贴板记录")
                    }
                }
            };
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                w.set_history_clear_confirm_open(false);
                sync_history_page(&w, &handles, false);
                w.set_notice_text(notice.into());
                w.set_notice_is_error(false);
            }
        });
    }
}

pub(super) fn refresh_history_on_slint_thread() {
    let win = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.win.as_ref()?.upgrade())
    });
    if let Some(w) = win {
        if w.get_active_tab() == 4 {
            sync_history_page_for_win(&w, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_cache_evicts_when_budget_exceeded() {
        let img = slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
            1024, 1024,
        ));
        let mut cache = std::collections::HashMap::new();
        for id in 0..10u64 {
            insert_thumb_cache(&mut cache, id, img.clone());
        }
        let used: usize = cache.values().map(slint_image_bytes).sum();
        assert!(used <= THUMB_CACHE_BUDGET_BYTES);
        assert_eq!(cache.len(), 8);
        assert!(cache.contains_key(&9));
    }
}
