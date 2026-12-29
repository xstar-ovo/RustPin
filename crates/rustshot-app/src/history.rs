//! 本地历史记录仓库（按保留天数过期，支持分类、时间筛选与分类内去重）。
//!
//! 索引以原子写入的 v2 TSV（字段统一转义）维护在 `<DataDir>/history/index.tsv`：
//! - 首行魔数标识 v2 格式；旧版无头索引在无坏行时读取后自动迁移；
//! - 图片（截图 / 贴图 / 剪贴板图片）以 PNG 落盘并预生成轻量缩略图；
//! - 录屏记录仅引用外部成品路径（`.mp4` / `.gif`）并在仓库内保存首帧缩略图，
//!   删除或清空历史时**绝不删除**外部录屏成品文件；
//! - 剪贴板文本将完整 UTF-8 内容保存至 `clip_<id>.txt`，并在索引中保留单行摘要。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rustshot_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustshot_platform::{atomic_write_file, local_time_offset_secs};

use crate::config::AppConfig;

const INDEX_V2_HEADER: &str = "#rustshot-history-v2";
const THUMB_MAX_W: u32 = 320;
const THUMB_MAX_H: u32 = 200;
const TEXT_PREVIEW_CHARS: usize = 140;
pub const MIN_RETENTION_DAYS: u32 = 1;
pub const MAX_RETENTION_DAYS: u32 = 999;
pub const DEFAULT_RETENTION_DAYS: u32 = 7;

// 主控制器与设置页各自持有 HistoryStore，索引读写必须串行化并在写入前同步磁盘最新状态。
static HISTORY_LOCK: Mutex<()> = Mutex::new(());

fn lock_history() -> MutexGuard<'static, ()> {
    HISTORY_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// 历史记录分类 tab。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryCategory {
    Screenshot,
    Recording,
    Pin,
    Clipboard,
}

impl HistoryCategory {
    pub const fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Recording,
            2 => Self::Pin,
            3 => Self::Clipboard,
            _ => Self::Screenshot,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Screenshot => "screenshot",
            Self::Recording => "recording",
            Self::Pin => "pin",
            Self::Clipboard => "clipboard",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "screenshot" => Some(Self::Screenshot),
            "recording" => Some(Self::Recording),
            "pin" => Some(Self::Pin),
            "clipboard" => Some(Self::Clipboard),
            _ => None,
        }
    }

    /// 兼容旧版 6 列索引中无 `category` 字段的历史数据。
    pub fn infer_from_legacy_kind(kind: &str) -> Self {
        if kind.contains("录屏") {
            Self::Recording
        } else if kind.contains("贴图") {
            Self::Pin
        } else if kind.contains("剪贴板") || kind.contains("剪切板") {
            Self::Clipboard
        } else {
            Self::Screenshot
        }
    }
}

/// 时间范围筛选选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryTimeRange {
    All,
    Today,
    Last7Days,
    Last30Days,
}

impl HistoryTimeRange {
    pub const fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Today,
            2 => Self::Last7Days,
            3 => Self::Last30Days,
            _ => Self::All,
        }
    }

    pub fn matches(self, timestamp: u64, now_secs: u64, offset_secs: i64) -> bool {
        let local_now = now_secs as i64 + offset_secs;
        let today_day = local_now.div_euclid(86_400);
        let today_start_utc = (today_day * 86_400 - offset_secs).max(0) as u64;
        match self {
            Self::All => true,
            Self::Today => timestamp >= today_start_utc,
            Self::Last7Days => timestamp >= today_start_utc.saturating_sub(6 * 86_400),
            Self::Last30Days => timestamp >= today_start_utc.saturating_sub(29 * 86_400),
        }
    }
}

/// 历史条目载荷类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryPayloadKind {
    Image,
    Video,
    Text,
}

impl HistoryPayloadKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Text => "text",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "video" => Self::Video,
            "text" => Self::Text,
            _ => Self::Image,
        }
    }
}

/// 单条历史记录元数据。
#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub id: u64,
    pub timestamp: u64,
    pub width: u32,
    pub height: u32,
    pub category: HistoryCategory,
    pub payload: HistoryPayloadKind,
    pub kind: String,
    pub path: PathBuf,
    pub thumb_path: Option<PathBuf>,
    pub preview: String,
    pub content_hash: u64,
}

impl HistoryEntry {
    /// 返回面向用户展示的语义化内容类型标签（避免冗余的「复制 / 贴图 / 保存」动作词）。
    pub fn display_tag(&self) -> &'static str {
        match self.payload {
            HistoryPayloadKind::Image => {
                if self.category == HistoryCategory::Pin {
                    "贴图"
                } else {
                    "截图"
                }
            }
            HistoryPayloadKind::Video => {
                if self
                    .path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
                {
                    "GIF"
                } else {
                    "视频"
                }
            }
            HistoryPayloadKind::Text => {
                if is_likely_url(&self.preview) {
                    "链接"
                } else {
                    "文字"
                }
            }
        }
    }
}

/// 本地历史记录仓库（按保留天数过期，分类内去重）。
pub struct HistoryStore {
    root: PathBuf,
    entries: Vec<HistoryEntry>,
    retention_days: u32,
}

impl HistoryStore {
    pub fn open_default() -> Self {
        let config = AppConfig::load();
        Self::open_with_retention(
            AppConfig::app_data_dir().join("history"),
            config.history_retention_days,
        )
    }

    pub(crate) fn open_with_retention(root: PathBuf, retention_days: u32) -> Self {
        let mut store = Self {
            root,
            entries: Vec::new(),
            retention_days: retention_days.clamp(MIN_RETENTION_DAYS, MAX_RETENTION_DAYS),
        };
        store.reload();
        store
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn retention_days(&self) -> u32 {
        self.retention_days
    }

    /// 更新保留天数（限幅 1-999 天）；数值变化时立即重载索引并清理过期记录。
    pub fn set_retention_days(&mut self, days: u32) {
        let days = days.clamp(MIN_RETENTION_DAYS, MAX_RETENTION_DAYS);
        if days == self.retention_days {
            return;
        }
        self.retention_days = days;
        let _guard = lock_history();
        let _ = self.reload_locked();
    }

    fn index_path(&self) -> PathBuf {
        self.root.join("index.tsv")
    }

    fn next_id(&self) -> (u64, u64) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let now_ms = now.as_millis() as u64;
        let max_existing = self.entries.iter().map(|e| e.id).max().unwrap_or(0);
        let id = now_ms.max(max_existing.saturating_add(1));
        (id, now.as_secs())
    }

    pub fn reload(&mut self) {
        let _guard = lock_history();
        let _ = self.reload_locked();
    }

    fn reload_locked(&mut self) -> std::io::Result<()> {
        let content = match fs::read_to_string(self.index_path()) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err),
        };
        self.entries.clear();
        let mut is_v2 = false;
        let data = if let Some(rest) = content.strip_prefix(INDEX_V2_HEADER) {
            is_v2 = true;
            rest.strip_prefix("\r\n")
                .or_else(|| rest.strip_prefix('\n'))
                .unwrap_or(rest)
        } else {
            content.as_str()
        };
        let mut any_remapped = false;
        let mut had_bad_line = false;
        for line in data.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            let entry = if parts.len() >= 11 {
                let (Ok(id), Ok(ts), Ok(w), Ok(h), Ok(hash)) = (
                    parts[0].parse::<u64>(),
                    parts[1].parse::<u64>(),
                    parts[2].parse::<u32>(),
                    parts[3].parse::<u32>(),
                    parts[9].parse::<u64>(),
                ) else {
                    had_bad_line = true;
                    continue;
                };
                let category = HistoryCategory::from_key(parts[4])
                    .unwrap_or_else(|| HistoryCategory::infer_from_legacy_kind(parts[6]));
                let payload = HistoryPayloadKind::from_key(parts[5]);
                let raw_path = if is_v2 {
                    unescape_tsv(parts[7])
                } else {
                    parts[7].to_string()
                };
                let (path, remapped_p) = resolve_relocated_path(&self.root, &raw_path);
                any_remapped |= remapped_p;
                let thumb_path = if parts[8].is_empty() {
                    None
                } else {
                    let raw_thumb = if is_v2 {
                        unescape_tsv(parts[8])
                    } else {
                        parts[8].to_string()
                    };
                    let (tp, remapped_t) = resolve_relocated_path(&self.root, &raw_thumb);
                    any_remapped |= remapped_t;
                    if tp.is_file() {
                        Some(tp)
                    } else {
                        any_remapped = true;
                        None
                    }
                };
                if !path.is_file() {
                    any_remapped = true;
                    continue;
                }
                HistoryEntry {
                    id,
                    timestamp: ts,
                    width: w,
                    height: h,
                    category,
                    payload,
                    kind: unescape_tsv(parts[6]),
                    path,
                    thumb_path,
                    preview: unescape_tsv(parts[10]),
                    content_hash: hash,
                }
            } else if parts.len() >= 6 {
                // 兼容旧版 6 列索引（仅截图 PNG）。
                let (Ok(id), Ok(ts), Ok(w), Ok(h)) = (
                    parts[0].parse::<u64>(),
                    parts[1].parse::<u64>(),
                    parts[2].parse::<u32>(),
                    parts[3].parse::<u32>(),
                ) else {
                    had_bad_line = true;
                    continue;
                };
                let (path, remapped) = resolve_relocated_path(&self.root, parts[5]);
                any_remapped |= remapped;
                if !path.is_file() {
                    any_remapped = true;
                    continue;
                }
                let kind = parts[4].to_string();
                let category = HistoryCategory::infer_from_legacy_kind(&kind);
                HistoryEntry {
                    id,
                    timestamp: ts,
                    width: w,
                    height: h,
                    category,
                    payload: HistoryPayloadKind::Image,
                    kind,
                    path,
                    thumb_path: None,
                    preview: String::new(),
                    content_hash: 0,
                }
            } else {
                had_bad_line = true;
                continue;
            };
            self.entries.push(entry);
        }
        let needs_v2_migration = !is_v2 && !data.trim().is_empty() && !had_bad_line;
        if !had_bad_line && (any_remapped || needs_v2_migration) {
            let _ = self.save_index();
        }
        self.cleanup_expired_locked();
        if !had_bad_line {
            self.cleanup_orphans();
        }
        Ok(())
    }

    /// 清理所有分类中超过保留期的条目（保留期以秒为粒度），调用方需持有 `HISTORY_LOCK`。
    fn cleanup_expired_locked(&mut self) -> usize {
        let cutoff = now_secs().saturating_sub(u64::from(self.retention_days) * 86_400);
        let mut kept = Vec::with_capacity(self.entries.len());
        let mut removed = Vec::new();
        for entry in std::mem::take(&mut self.entries) {
            if entry.timestamp < cutoff {
                removed.push(entry);
            } else {
                kept.push(entry);
            }
        }
        if removed.is_empty() {
            self.entries = kept;
            return 0;
        }
        for e in &removed {
            self.remove_entry_files(e);
        }
        self.entries = kept;
        let _ = self.save_index();
        removed.len()
    }

    /// 清理仓库目录内未被索引引用的本项目受管文件，不动其它文件。
    fn cleanup_orphans(&self) {
        let referenced: HashSet<String> = self
            .entries
            .iter()
            .flat_map(|e| [Some(&e.path), e.thumb_path.as_ref()])
            .flatten()
            .filter(|p| p.starts_with(&self.root))
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        let Ok(read_dir) = fs::read_dir(&self.root) else {
            return;
        };
        for dent in read_dir.flatten() {
            let path = dent.path();
            if !path.is_file() {
                continue;
            }
            let name = dent.file_name().to_string_lossy().into_owned();
            if is_managed_history_file(&name) && !referenced.contains(&name) {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn save_index(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let mut out = String::with_capacity(self.entries.len() * 128 + INDEX_V2_HEADER.len() + 1);
        out.push_str(INDEX_V2_HEADER);
        out.push('\n');
        for e in &self.entries {
            let thumb = e
                .thumb_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                e.id,
                e.timestamp,
                e.width,
                e.height,
                e.category.key(),
                e.payload.key(),
                escape_tsv(&e.kind),
                escape_tsv(&e.path.display().to_string()),
                escape_tsv(&thumb),
                e.content_hash,
                escape_tsv(&e.preview),
            ));
        }
        atomic_write_file(&self.index_path(), out.as_bytes())
    }

    /// 归档一条图像记录（截图 / 贴图 / 长截图 / 剪贴板图片）。
    pub fn record_frame(
        &mut self,
        frame: &CapturedFrame,
        category: HistoryCategory,
        kind: &str,
    ) -> std::io::Result<HistoryEntry> {
        let _guard = lock_history();
        self.reload_locked()?;
        self.record_frame_internal(frame, category, kind, hash_frame(frame))
    }

    /// 归档系统剪贴板捕获的图片（分类内相同内容复用旧条目）。
    pub fn record_clipboard_image(
        &mut self,
        frame: &CapturedFrame,
    ) -> std::io::Result<Option<HistoryEntry>> {
        let _guard = lock_history();
        self.reload_locked()?;
        let entry = self.record_frame_internal(
            frame,
            HistoryCategory::Clipboard,
            "剪贴板 · 图片",
            hash_frame(frame),
        )?;
        Ok(Some(entry))
    }

    fn find_duplicate_image(
        &mut self,
        category: HistoryCategory,
        content_hash: u64,
    ) -> Option<usize> {
        let mut removed = false;
        let mut i = 0;
        while i < self.entries.len() {
            if self.entries[i].category != category
                || self.entries[i].payload != HistoryPayloadKind::Image
            {
                i += 1;
                continue;
            }
            if !self.entries[i].path.is_file() {
                self.entries.remove(i);
                removed = true;
                continue;
            }
            if self.entries[i].content_hash == 0 {
                let Some(frame) = Self::load_frame(&self.entries[i].path) else {
                    self.entries.remove(i);
                    removed = true;
                    continue;
                };
                self.entries[i].content_hash = hash_frame(&frame);
            }
            if self.entries[i].content_hash == content_hash {
                if removed {
                    let _ = self.save_index();
                }
                return Some(i);
            }
            i += 1;
        }
        if removed {
            let _ = self.save_index();
        }
        None
    }

    fn record_frame_internal(
        &mut self,
        frame: &CapturedFrame,
        category: HistoryCategory,
        kind: &str,
        content_hash: u64,
    ) -> std::io::Result<HistoryEntry> {
        if let Some(pos) = self.find_duplicate_image(category, content_hash) {
            let mut entry = self.entries.remove(pos);
            entry.timestamp = now_secs();
            self.entries.insert(0, entry.clone());
            self.save_index()?;
            return Ok(entry);
        }
        fs::create_dir_all(&self.root)?;
        let (id, ts) = self.next_id();
        let prefix = match category {
            HistoryCategory::Clipboard => "clip",
            HistoryCategory::Pin => "pin",
            _ => "shot",
        };
        let path = self.root.join(format!("{prefix}_{id}.png"));
        let png_bytes = frame
            .encode_png()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        fs::write(&path, png_bytes)?;

        let thumb_path = build_thumbnail_png(frame, THUMB_MAX_W, THUMB_MAX_H).and_then(|bytes| {
            let tp = self.root.join(format!("thumb_{id}.png"));
            fs::write(&tp, bytes).ok().map(|()| tp)
        });

        let entry = HistoryEntry {
            id,
            timestamp: ts,
            width: frame.width(),
            height: frame.height(),
            category,
            payload: HistoryPayloadKind::Image,
            kind: kind.to_string(),
            path,
            thumb_path,
            preview: String::new(),
            content_hash,
        };
        self.entries.insert(0, entry.clone());
        if let Err(err) = self.save_index() {
            self.entries.remove(0);
            self.remove_entry_files(&entry);
            return Err(err);
        }
        Ok(entry)
    }

    /// 归档系统剪贴板捕获的文本（自动过滤空白，分类内相同内容复用旧条目）。
    pub fn record_clipboard_text(&mut self, text: &str) -> std::io::Result<Option<HistoryEntry>> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let _guard = lock_history();
        self.reload_locked()?;
        let hash = fnv1a_bytes(text.as_bytes());
        if let Some(pos) = self.entries.iter().position(|e| {
            e.category == HistoryCategory::Clipboard
                && e.payload == HistoryPayloadKind::Text
                && e.content_hash == hash
                && e.path.is_file()
        }) {
            let mut entry = self.entries.remove(pos);
            entry.timestamp = now_secs();
            self.entries.insert(0, entry.clone());
            self.save_index()?;
            return Ok(Some(entry));
        }
        fs::create_dir_all(&self.root)?;
        let (id, ts) = self.next_id();
        let path = self.root.join(format!("clip_{id}.txt"));
        fs::write(&path, text.as_bytes())?;

        let char_count = text.chars().count() as u32;
        let preview = make_text_preview(text, TEXT_PREVIEW_CHARS);
        let entry = HistoryEntry {
            id,
            timestamp: ts,
            width: char_count,
            height: 0,
            category: HistoryCategory::Clipboard,
            payload: HistoryPayloadKind::Text,
            kind: "剪贴板 · 文本".to_string(),
            path,
            thumb_path: None,
            preview,
            content_hash: hash,
        };
        self.entries.insert(0, entry.clone());
        if let Err(err) = self.save_index() {
            self.entries.remove(0);
            let _ = fs::remove_file(&entry.path);
            return Err(err);
        }
        Ok(Some(entry))
    }

    /// 归档一条录屏成品记录（仅保存索引与仓库内首帧缩略图，不拷贝原视频）。
    pub fn record_video(
        &mut self,
        video_path: &Path,
        duration_ms: u64,
        bytes: u64,
        _frames: u32,
        thumbnail: Option<&(u32, u32, Vec<u8>)>,
    ) -> std::io::Result<HistoryEntry> {
        let _guard = lock_history();
        self.reload_locked()?;
        fs::create_dir_all(&self.root)?;
        let (id, ts) = self.next_id();
        let (w, h, thumb_path) = if let Some((tw, th, bgra)) = thumbnail {
            let tp = encode_bgra_thumbnail_png(*tw, *th, bgra, THUMB_MAX_W, THUMB_MAX_H).and_then(
                |png| {
                    let p = self.root.join(format!("thumb_{id}.png"));
                    fs::write(&p, png).ok().map(|()| p)
                },
            );
            (*tw, *th, tp)
        } else {
            (0, 0, None)
        };
        let is_gif = video_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"));
        let kind = if is_gif {
            "录屏 · GIF"
        } else {
            "录屏 · MP4"
        };
        let preview = format!(
            "{} · {}",
            crate::format::format_duration(duration_ms),
            crate::format::format_size(bytes)
        );
        let entry = HistoryEntry {
            id,
            timestamp: ts,
            width: w,
            height: h,
            category: HistoryCategory::Recording,
            payload: HistoryPayloadKind::Video,
            kind: kind.to_string(),
            path: video_path.to_path_buf(),
            thumb_path,
            preview,
            content_hash: 0,
        };
        self.entries.insert(0, entry.clone());
        if let Err(err) = self.save_index() {
            self.entries.remove(0);
            if let Some(tp) = &entry.thumb_path {
                let _ = fs::remove_file(tp);
            }
            return Err(err);
        }
        Ok(entry)
    }

    /// 删除单条记录（仅清理仓库内部受管文件，绝不删除外部录屏视频）。
    pub fn delete(&mut self, id: u64) {
        let _guard = lock_history();
        if self.reload_locked().is_err() {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            let removed = self.entries.remove(pos);
            self.remove_entry_files(&removed);
            let _ = self.save_index();
        }
    }

    /// 清空指定分类的历史记录，返回实际删除条数。
    ///
    /// 仅清理仓库内部缓存文件，绝不删除外部录屏视频或系统当前剪贴板。
    pub fn clear_category(&mut self, category: HistoryCategory) -> usize {
        let _guard = lock_history();
        if self.reload_locked().is_err() {
            return 0;
        }
        let mut kept = Vec::with_capacity(self.entries.len());
        let mut removed = Vec::new();
        for entry in std::mem::take(&mut self.entries) {
            if entry.category == category {
                removed.push(entry);
            } else {
                kept.push(entry);
            }
        }
        for e in &removed {
            self.remove_entry_files(e);
        }
        self.entries = kept;
        if !removed.is_empty() {
            let _ = self.save_index();
        }
        removed.len()
    }

    fn remove_entry_files(&self, entry: &HistoryEntry) {
        remove_if_managed_inside_root(&self.root, &entry.path);
        if let Some(tp) = &entry.thumb_path {
            remove_if_managed_inside_root(&self.root, tp);
        }
    }

    /// 从历史 PNG 解码还原为 BGRA `CapturedFrame`（用于重新贴图/复制/另存为）。
    pub fn load_frame(path: &Path) -> Option<CapturedFrame> {
        let bytes = fs::read(path).ok()?;
        CapturedFrame::decode_png(PhysicalPoint::new(0, 0), &bytes)
    }

    /// 读取剪贴板文本条目的完整内容。
    pub fn load_text(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok()
    }
}

/// 生成供 UI 列表展示的相对时间字符串（基于当前系统本地时区）。
pub fn format_entry_time(timestamp: u64, now_secs: u64, offset_secs: i64) -> String {
    let local_ts = timestamp as i64 + offset_secs;
    let local_now = now_secs as i64 + offset_secs;
    let entry_day = local_ts.div_euclid(86_400);
    let today_day = local_now.div_euclid(86_400);
    let tod = local_ts.rem_euclid(86_400);
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    if entry_day == today_day {
        format!("今天 {hour:02}:{minute:02}")
    } else if entry_day == today_day - 1 {
        format!("昨天 {hour:02}:{minute:02}")
    } else {
        let (y, m, d) = civil_from_days(entry_day);
        let (ny, _, _) = civil_from_days(today_day);
        if y == ny {
            format!("{m:02}-{d:02} {hour:02}:{minute:02}")
        } else {
            format!("{y:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
        }
    }
}

pub fn now_unix_and_offset() -> (u64, i64) {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    (now_secs, local_time_offset_secs())
}

fn resolve_relocated_path(root: &Path, raw: &str) -> (PathBuf, bool) {
    let raw_path = PathBuf::from(raw);
    if raw_path.is_file() {
        return (raw_path, false);
    }
    if let Some(name) = raw_path.file_name() {
        let relocated = root.join(name);
        if relocated.is_file() {
            return (relocated, true);
        }
    }
    (raw_path, false)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 仅匹配历史仓库自己生成的文件名：shot_/pin_/thumb_<id>.png 与 clip_<id>.png/.txt。
fn is_managed_history_file(name: &str) -> bool {
    let Some((prefix, rest)) = name.split_once('_') else {
        return false;
    };
    let stem = match prefix {
        "shot" | "pin" | "thumb" => match rest.strip_suffix(".png") {
            Some(stem) => stem,
            None => return false,
        },
        "clip" => match rest
            .strip_suffix(".png")
            .or_else(|| rest.strip_suffix(".txt"))
        {
            Some(stem) => stem,
            None => return false,
        },
        _ => return false,
    };
    !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_digit())
}

fn remove_if_managed_inside_root(root: &Path, path: &Path) {
    if path.starts_with(root)
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_managed_history_file)
    {
        let _ = fs::remove_file(path);
    }
}

fn escape_tsv(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn unescape_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 判断文本摘要是否为常见 URL 链接（用于卡片语义标签显示「链接」）。
pub fn is_likely_url(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else if let Some(r) = lower.strip_prefix("ftp://") {
        r
    } else if let Some(r) = lower.strip_prefix("www.") {
        r
    } else {
        return false;
    };
    !rest.is_empty() && rest.contains('.')
}

/// 从 URL 链接中提取简洁域名（如 `github.com`），失败时返回 `None`。
pub fn extract_url_host(text: &str) -> Option<String> {
    if !is_likely_url(text) {
        return None;
    }
    let trimmed = text.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("HTTPS://"))
        .or_else(|| trimmed.strip_prefix("http://"))
        .or_else(|| trimmed.strip_prefix("HTTP://"))
        .or_else(|| trimmed.strip_prefix("ftp://"))
        .or_else(|| trimmed.strip_prefix("FTP://"))
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let host = authority
        .strip_prefix("www.")
        .or_else(|| authority.strip_prefix("WWW."))
        .unwrap_or(authority);
    (!host.is_empty()).then(|| host.to_string())
}

fn make_text_preview(text: &str, max_chars: usize) -> String {
    let collapsed = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut preview: String = collapsed.chars().take(max_chars).collect();
    if collapsed.chars().count() > max_chars {
        preview.push('…');
    }
    preview
}

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv1a_update(mut h: u64, data: &[u8]) -> u64 {
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn fnv1a_bytes(data: &[u8]) -> u64 {
    let h = fnv1a_update(FNV1A_OFFSET_BASIS, data);
    // 保证非零，方便区分“未计算哈希”的旧条目。
    if h == 0 {
        1
    } else {
        h
    }
}

fn hash_frame(frame: &CapturedFrame) -> u64 {
    let mut h = fnv1a_update(FNV1A_OFFSET_BASIS, &frame.width().to_le_bytes());
    h = fnv1a_update(h, &frame.height().to_le_bytes());
    h = fnv1a_update(h, &frame.bgra);
    if h == 0 {
        1
    } else {
        h
    }
}

fn build_thumbnail_png(frame: &CapturedFrame, max_w: u32, max_h: u32) -> Option<Vec<u8>> {
    encode_bgra_thumbnail_png(frame.width(), frame.height(), &frame.bgra, max_w, max_h)
}

fn encode_bgra_thumbnail_png(
    src_w: u32,
    src_h: u32,
    bgra: &[u8],
    max_w: u32,
    max_h: u32,
) -> Option<Vec<u8>> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    if sw == 0 || sh == 0 || bgra.len() < sw * sh * 4 {
        return None;
    }
    let scale = (max_w as f32 / sw as f32)
        .min(max_h as f32 / sh as f32)
        .min(1.0);
    let tw = ((sw as f32 * scale).round() as usize).max(1);
    let th = ((sh as f32 * scale).round() as usize).max(1);
    let mut dst = vec![0u8; tw * th * 4];
    for ty in 0..th {
        let sy = (ty * sh / th).min(sh - 1);
        for tx in 0..tw {
            let sx = (tx * sw / tw).min(sw - 1);
            let s_off = (sy * sw + sx) * 4;
            let d_off = (ty * tw + tx) * 4;
            dst[d_off..d_off + 4].copy_from_slice(&bgra[s_off..s_off + 4]);
        }
    }
    let thumb = CapturedFrame::new(PhysicalRect::new(0, 0, tw as u32, th as u32), dst).ok()?;
    thumb.encode_png().ok()
}

/// Howard Hinnant 公历日期换算算法（Unix epoch 天数 -> 年/月/日）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_index_and_key_match_tabs() {
        let tabs = [
            (0, HistoryCategory::Screenshot, "screenshot"),
            (1, HistoryCategory::Recording, "recording"),
            (2, HistoryCategory::Pin, "pin"),
            (3, HistoryCategory::Clipboard, "clipboard"),
        ];
        for (idx, category, key) in tabs {
            assert_eq!(HistoryCategory::from_index(idx), category);
            assert_eq!(category as i32, idx);
            assert_eq!(category.key(), key);
            assert_eq!(HistoryCategory::from_key(key), Some(category));
        }
        assert_eq!(HistoryCategory::from_index(-1), HistoryCategory::Screenshot);
        assert_eq!(HistoryCategory::from_index(99), HistoryCategory::Screenshot);
        assert_eq!(HistoryCategory::from_key("all"), None);
    }

    fn temp_history(tag: &str) -> (PathBuf, PathBuf) {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "rustshot_history_{tag}_{}_{unique}",
            std::process::id()
        ));
        let root = base.join("history");
        fs::create_dir_all(&root).unwrap();
        (base, root)
    }

    fn test_frame(color: u8) -> CapturedFrame {
        CapturedFrame::new(PhysicalRect::new(0, 0, 2, 2), vec![color; 2 * 2 * 4]).unwrap()
    }

    #[test]
    fn retention_cleanup_removes_expired_entries_in_all_categories() {
        let (base, root) = temp_history("retention");
        let mut store = HistoryStore::open_with_retention(root.clone(), 7);
        let shot = store
            .record_frame(&test_frame(1), HistoryCategory::Screenshot, "截图")
            .unwrap();
        let pin = store
            .record_frame(&test_frame(2), HistoryCategory::Pin, "贴图")
            .unwrap();
        let clip_img = store
            .record_clipboard_image(&test_frame(3))
            .unwrap()
            .unwrap();
        let clip_txt = store.record_clipboard_text("old text").unwrap().unwrap();
        let external = base.join("rec.mp4");
        fs::write(&external, b"video").unwrap();
        let video = store.record_video(&external, 1_000, 5, 1, None).unwrap();
        let kept = store
            .record_frame(&test_frame(4), HistoryCategory::Screenshot, "截图")
            .unwrap();
        let old_ts = now_secs() - 8 * 86_400;
        for id in [shot.id, pin.id, clip_img.id, clip_txt.id, video.id] {
            store
                .entries
                .iter_mut()
                .find(|e| e.id == id)
                .unwrap()
                .timestamp = old_ts;
        }
        let shot_path = shot.path.clone();
        let pin_path = pin.path.clone();
        let clip_img_path = clip_img.path.clone();
        let clip_txt_path = clip_txt.path.clone();

        assert_eq!(store.cleanup_expired_locked(), 5);
        assert_eq!(store.entries.len(), 1);
        assert_eq!(store.entries[0].id, kept.id);
        assert!(kept.path.is_file());
        assert!(!shot_path.exists());
        assert!(!pin_path.exists());
        assert!(!clip_img_path.exists());
        assert!(!clip_txt_path.exists());
        assert!(external.is_file());

        store.set_retention_days(0);
        assert_eq!(store.retention_days(), MIN_RETENTION_DAYS);
        store.set_retention_days(10_000);
        assert_eq!(store.retention_days(), MAX_RETENTION_DAYS);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dedupe_is_per_category_and_moves_existing_entry_to_top() {
        let (base, root) = temp_history("dedupe");
        let mut store = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        let frame = test_frame(10);
        let first = store
            .record_frame(&frame, HistoryCategory::Screenshot, "截图")
            .unwrap();
        let second = store
            .record_frame(&test_frame(11), HistoryCategory::Screenshot, "截图")
            .unwrap();
        let old_ts = now_secs().saturating_sub(60);
        store
            .entries
            .iter_mut()
            .find(|e| e.id == first.id)
            .unwrap()
            .timestamp = old_ts;
        let file_count = || {
            fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|e| e.path().is_file())
                .count()
        };
        let files_before = file_count();

        let hit = store
            .record_frame(&frame, HistoryCategory::Screenshot, "截图")
            .unwrap();
        assert_eq!(store.entries.len(), 2);
        assert_eq!(store.entries[0].id, first.id);
        assert_eq!(hit.id, first.id);
        assert_eq!(hit.path, first.path);
        assert_eq!(hit.category, HistoryCategory::Screenshot);
        assert_eq!(hit.kind, "截图");
        assert!(hit.timestamp > old_ts);
        assert_eq!(file_count(), files_before);
        assert!(store.entries.iter().any(|e| e.id == second.id));

        let pin = store
            .record_frame(&frame, HistoryCategory::Pin, "贴图")
            .unwrap();
        assert_ne!(pin.id, first.id);
        assert_eq!(store.entries.len(), 3);
        let clip_img = store.record_clipboard_image(&frame).unwrap().unwrap();
        assert_eq!(clip_img.category, HistoryCategory::Clipboard);
        assert_ne!(clip_img.id, pin.id);
        assert_eq!(store.entries.len(), 4);

        let hit_again = store
            .record_frame(&frame, HistoryCategory::Screenshot, "截图")
            .unwrap();
        assert_eq!(hit_again.id, first.id);
        assert_eq!(store.entries.len(), 4);
        assert_eq!(store.entries[0].id, first.id);

        let text_a = store.record_clipboard_text("alpha").unwrap().unwrap();
        let text_b = store.record_clipboard_text("beta").unwrap().unwrap();
        assert_eq!(store.entries.len(), 6);
        let old_text_ts = now_secs().saturating_sub(60);
        store
            .entries
            .iter_mut()
            .find(|e| e.id == text_a.id)
            .unwrap()
            .timestamp = old_text_ts;
        let text_hit = store.record_clipboard_text("alpha").unwrap().unwrap();
        assert_eq!(text_hit.id, text_a.id);
        assert_eq!(store.entries.len(), 6);
        assert_eq!(store.entries[0].id, text_a.id);
        assert!(text_hit.timestamp > old_text_ts);
        assert!(store.entries.iter().any(|e| e.id == text_b.id));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn reload_rewrites_dangling_index_and_cleans_only_managed_orphans() {
        let (base, root) = temp_history("orphans");
        let mut store = HistoryStore::open_with_retention(root.clone(), 30);
        let a = store
            .record_frame(&test_frame(21), HistoryCategory::Screenshot, "截图")
            .unwrap();
        let b = store
            .record_frame(&test_frame(22), HistoryCategory::Screenshot, "截图")
            .unwrap();
        let external = base.join("rec.mp4");
        fs::write(&external, b"video").unwrap();
        let video = store
            .record_video(&external, 1_000, 5, 1, Some(&(2, 2, vec![9u8; 2 * 2 * 4])))
            .unwrap();
        let a_thumb = a.thumb_path.clone().unwrap();
        let video_thumb = video.thumb_path.clone().unwrap();
        fs::remove_file(&b.path).unwrap();
        fs::remove_file(&a_thumb).unwrap();

        let managed_orphans = [
            "shot_9999999999999.png",
            "thumb_9999999999999.png",
            "clip_9999999999999.txt",
        ];
        let untouched = ["shot_abc.png", "thumb_1.txt", "notes.png", "keep.txt"];
        for name in managed_orphans.iter().chain(untouched.iter()) {
            fs::write(root.join(name), b"x").unwrap();
        }

        store.reload();
        assert_eq!(store.entries.len(), 2);
        assert!(store.entries.iter().all(|e| e.id != b.id));
        let a_after = store.entries.iter().find(|e| e.id == a.id).unwrap();
        assert!(a_after.thumb_path.is_none());
        assert!(store.entries.iter().any(|e| e.id == video.id));
        let index = fs::read_to_string(root.join("index.tsv")).unwrap();
        assert!(!index.contains(&b.path.display().to_string()));
        assert!(!index.contains(&a_thumb.display().to_string()));
        for name in managed_orphans {
            assert!(!root.join(name).exists(), "{name} should be removed");
        }
        for name in untouched {
            assert!(root.join(name).exists(), "{name} should be kept");
        }
        assert!(a.path.is_file());
        assert!(video_thumb.is_file());
        assert!(external.is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dedupe_recreates_file_when_entry_file_missing() {
        let (base, root) = temp_history("dedupe_missing");
        let mut store = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        let frame = test_frame(20);
        let first = store
            .record_frame(&frame, HistoryCategory::Screenshot, "截图")
            .unwrap();
        fs::remove_file(&first.path).unwrap();
        let again = store
            .record_frame(&frame, HistoryCategory::Screenshot, "截图")
            .unwrap();
        assert_eq!(store.entries.len(), 1);
        assert!(again.path.is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn writes_reload_latest_index_across_stores() {
        let (base, root) = temp_history("multi_store");
        let mut main = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        let mut settings = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        let from_main = main.record_clipboard_text("from main").unwrap().unwrap();
        let from_settings = settings
            .record_clipboard_text("from settings")
            .unwrap()
            .unwrap();
        settings.delete(from_main.id);
        let after_delete = main.record_clipboard_text("after delete").unwrap().unwrap();

        let check = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        let ids: Vec<u64> = check.entries().iter().map(|e| e.id).collect();
        assert!(!ids.contains(&from_main.id));
        assert!(ids.contains(&from_settings.id));
        assert!(ids.contains(&after_delete.id));
        assert_eq!(ids.len(), 2);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn v2_index_round_trips_paths_and_escaped_fields() {
        let (base, root) = temp_history("v2_roundtrip");
        let mut store = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        let frame = test_frame(31);
        let shot = store
            .record_frame(&frame, HistoryCategory::Screenshot, "截\t图\n")
            .unwrap();
        let text = "第一行\t带制表符\n第二行\\带反斜杠";
        let clip = store.record_clipboard_text(text).unwrap().unwrap();
        let raw = fs::read_to_string(root.join("index.tsv")).unwrap();
        assert!(raw.starts_with(INDEX_V2_HEADER));

        let reopened = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        let shot_after = reopened.entries().iter().find(|e| e.id == shot.id).unwrap();
        assert_eq!(shot_after.path, shot.path);
        assert_eq!(shot_after.kind, "截\t图\n");
        let clip_after = reopened.entries().iter().find(|e| e.id == clip.id).unwrap();
        assert_eq!(clip_after.preview, clip.preview);
        assert_eq!(
            HistoryStore::load_text(&clip_after.path).as_deref(),
            Some(text)
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn legacy_index_migrates_path_with_windows_backslashes() {
        let (base, root) = temp_history("legacy_migrate");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("shot_legacy.png");
        fs::write(&file, b"x").unwrap();
        let line = format!(
            "1\t{}\t10\t10\tscreenshot\timage\t截图\t{}\t\t0\t\n",
            now_secs(),
            file.display()
        );
        fs::write(root.join("index.tsv"), line).unwrap();

        let store = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        assert_eq!(store.entries().len(), 1);
        assert_eq!(store.entries()[0].path, file);
        let raw = fs::read_to_string(root.join("index.tsv")).unwrap();
        assert!(raw.starts_with(INDEX_V2_HEADER));
        let reopened = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        assert_eq!(reopened.entries()[0].path, file);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn bad_line_preserves_index_and_skips_orphan_cleanup() {
        let (base, root) = temp_history("bad_line");
        let missing = root.join("shot_999.png");
        let line = format!(
            "{INDEX_V2_HEADER}\nbad line\n1\t{}\t10\t10\tscreenshot\timage\t截图\t{}\t\t0\t\n",
            now_secs(),
            missing.display()
        );
        fs::write(root.join("index.tsv"), &line).unwrap();
        let orphan = root.join("shot_12345.png");
        fs::write(&orphan, b"x").unwrap();

        let store = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        assert!(store.entries().is_empty());
        assert_eq!(fs::read_to_string(root.join("index.tsv")).unwrap(), line);
        assert!(orphan.is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn reload_keeps_entries_when_index_unreadable() {
        let (base, root) = temp_history("unreadable");
        let mut store = HistoryStore::open_with_retention(root.clone(), DEFAULT_RETENTION_DAYS);
        store.record_clipboard_text("keep me").unwrap().unwrap();
        let index = root.join("index.tsv");
        fs::remove_file(&index).unwrap();
        fs::create_dir(&index).unwrap();

        store.reload();
        assert_eq!(store.entries().len(), 1);
        let _ = fs::remove_dir_all(&base);
    }
}
