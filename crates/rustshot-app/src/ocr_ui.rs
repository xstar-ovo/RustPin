//! 截图文字识别窗口模块（Slint 跨平台声明式 UI）。
//!
//! 视图与事件循环由 `ui/ocr_window.slint` 与 `settings_ui` 常驻 Slint 线程驱动；
//! 本模块保留纯跨平台的选区几何、词框选与剪贴板拼接逻辑。

use std::sync::atomic::{AtomicU64, Ordering};

use rustshot_core::{CapturedFrame, PhysicalRect};
use rustshot_ocr::{OcrConfig, OcrLine, OcrResult};
use rustshot_platform::PlatformError;

static NEXT_OCR_ID: AtomicU64 = AtomicU64::new(1);

/// 归一化矩形（相对原图宽高 `0.0..=1.0`），确保在任意缩放比例与窗口尺寸下精确贴合原图。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NormRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NormRect {
    pub(crate) fn from_points(ax: f32, ay: f32, bx: f32, by: f32) -> Self {
        let x0 = ax.min(bx).clamp(0.0, 1.0);
        let y0 = ay.min(by).clamp(0.0, 1.0);
        let x1 = ax.max(bx).clamp(0.0, 1.0);
        let y1 = ay.max(by).clamp(0.0, 1.0);
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0.0),
            h: (y1 - y0).max(0.0),
        }
    }

    pub(crate) fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub(crate) fn intersects(&self, other: &Self) -> bool {
        self.x < other.x + other.w
            && self.x + self.w > other.x
            && self.y < other.y + other.h
            && self.y + self.h > other.y
    }
}

pub(crate) struct SelectableWord {
    pub line_idx: usize,
    pub text: String,
    pub norm_bounds: NormRect,
}

/// 单个文字识别窗口的纯跨平台业务状态（零 Win32 / Slint 依赖）。
pub(crate) struct OcrState {
    pub frame_w: u32,
    pub frame_h: u32,
    pub provider: String,
    pub ocr_loading: bool,
    pub loading_frame: u8,
    pub ocr_error: Option<String>,
    pub lines: Vec<OcrLine>,
    pub words: Vec<SelectableWord>,
    pub selected_words: Vec<bool>,
    pub drag_anchor: Option<(f32, f32)>,
    pub drag_current: Option<(f32, f32)>,
    pub source_full_text: String,
    pub toast: Option<&'static str>,
}

impl OcrState {
    pub(crate) fn new(frame_w: u32, frame_h: u32) -> Self {
        Self {
            frame_w: frame_w.max(1),
            frame_h: frame_h.max(1),
            provider: String::new(),
            ocr_loading: true,
            loading_frame: 0,
            ocr_error: None,
            lines: Vec::new(),
            words: Vec::new(),
            selected_words: Vec::new(),
            drag_anchor: None,
            drag_current: None,
            source_full_text: String::new(),
            toast: None,
        }
    }

    pub(crate) fn norm_rect(&self, r: PhysicalRect) -> NormRect {
        let fw = self.frame_w.max(1) as f32;
        let fh = self.frame_h.max(1) as f32;
        let x = (r.x as f32 / fw).clamp(0.0, 1.0);
        let y = (r.y as f32 / fh).clamp(0.0, 1.0);
        let w = (r.width as f32 / fw).clamp(0.0, 1.0 - x);
        let h = (r.height as f32 / fh).clamp(0.0, 1.0 - y);
        NormRect { x, y, w, h }
    }

    pub(crate) fn apply_ocr_result(&mut self, provider: String, result: Result<OcrResult, String>) {
        self.ocr_loading = false;
        self.provider = provider;
        match result {
            Ok(res) => {
                self.words.clear();
                for (line_idx, line) in res.lines.iter().enumerate() {
                    if !line.words.is_empty() {
                        for w_item in &line.words {
                            self.words.push(SelectableWord {
                                line_idx,
                                text: w_item.text.clone(),
                                norm_bounds: self.norm_rect(w_item.bounds),
                            });
                        }
                    } else if line.bounds.width > 0 && line.bounds.height > 0 {
                        self.words.push(SelectableWord {
                            line_idx,
                            text: line.text.clone(),
                            norm_bounds: self.norm_rect(line.bounds),
                        });
                    }
                }
                self.selected_words = vec![false; self.words.len()];
                self.source_full_text = res.full_text();
                self.lines = res.lines;
                self.ocr_error = None;
            }
            Err(err) => {
                self.ocr_error = Some(err);
            }
        }
    }

    pub(crate) fn has_words(&self) -> bool {
        !self.words.is_empty() || !self.source_full_text.trim().is_empty()
    }

    fn hit_word(&self, nx: f32, ny: f32) -> Option<usize> {
        let pad_x = 2.0 / self.frame_w.max(1) as f32;
        let pad_y = 2.0 / self.frame_h.max(1) as f32;
        self.words.iter().enumerate().find_map(|(i, w)| {
            let padded = NormRect {
                x: (w.norm_bounds.x - pad_x).max(0.0),
                y: (w.norm_bounds.y - pad_y).max(0.0),
                w: (w.norm_bounds.w + pad_x * 2.0).min(1.0),
                h: (w.norm_bounds.h + pad_y * 2.0).min(1.0),
            };
            padded.contains(nx, ny).then_some(i)
        })
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.selected_words.iter().any(|&s| s)
    }

    pub(crate) fn selected_text(&self) -> String {
        if self.words.is_empty() {
            return self.source_full_text.clone();
        }
        let any_sel = self.selected_words.iter().any(|&s| s);
        let mut out = String::new();
        let mut last_line: Option<usize> = None;
        let mut last_ascii = false;
        for (i, w) in self.words.iter().enumerate() {
            if any_sel && !self.selected_words.get(i).copied().unwrap_or(false) {
                continue;
            }
            if let Some(prev) = last_line {
                if prev != w.line_idx {
                    out.push('\n');
                } else {
                    let cur_ascii = w.text.chars().next().is_some_and(|c| c.is_ascii());
                    if last_ascii && cur_ascii {
                        out.push(' ');
                    }
                }
            }
            out.push_str(&w.text);
            last_line = Some(w.line_idx);
            last_ascii = w.text.chars().last().is_some_and(|c| c.is_ascii());
        }
        out
    }

    pub(crate) fn copy_toast_label(&self) -> &'static str {
        if self.has_selection() {
            "已复制选中文字"
        } else {
            "已复制全部原文"
        }
    }

    pub(crate) fn copy_button_label(&self) -> &'static str {
        if self.has_selection() {
            "复制选中文字"
        } else {
            "复制全部原文"
        }
    }

    pub(crate) fn begin_drag(&mut self, nx: f32, ny: f32) {
        self.toast = None;
        self.selected_words.fill(false);
        self.drag_anchor = Some((nx, ny));
        self.drag_current = Some((nx, ny));
        self.update_drag_selection();
    }

    pub(crate) fn move_drag(&mut self, nx: f32, ny: f32) {
        if self.drag_anchor.is_some() {
            self.drag_current = Some((nx, ny));
            self.update_drag_selection();
        }
    }

    pub(crate) fn end_drag(&mut self) {
        self.drag_anchor = None;
        self.drag_current = None;
    }

    pub(crate) fn drag_rect(&self) -> Option<NormRect> {
        let (a, b) = (self.drag_anchor?, self.drag_current?);
        let rc = NormRect::from_points(a.0, a.1, b.0, b.1);
        (rc.w > 0.005 || rc.h > 0.005).then_some(rc)
    }

    fn update_drag_selection(&mut self) {
        let (Some(a), Some(b)) = (self.drag_anchor, self.drag_current) else {
            return;
        };
        let drag_rc = NormRect::from_points(a.0, a.1, b.0, b.1);
        let start_idx = self.hit_word(a.0, a.1);
        let end_idx = self.hit_word(b.0, b.1);
        let range = match (start_idx, end_idx) {
            (Some(i), Some(j)) => Some(i.min(j)..=i.max(j)),
            _ => None,
        };
        for (i, sel) in self.selected_words.iter_mut().enumerate() {
            let in_range = range.as_ref().is_some_and(|r| r.contains(&i));
            let in_box = self.words[i].norm_bounds.intersects(&drag_rc);
            *sel = in_range || in_box;
        }
    }

    pub(crate) fn select_line_at(&mut self, nx: f32, ny: f32) {
        if let Some(wi) = self.hit_word(nx, ny) {
            let line_idx = self.words[wi].line_idx;
            for (i, sel) in self.selected_words.iter_mut().enumerate() {
                *sel = self.words[i].line_idx == line_idx;
            }
            self.toast = None;
        }
    }

    pub(crate) fn select_all(&mut self) {
        self.selected_words.fill(true);
    }

    pub(crate) fn source_display_text(&self) -> String {
        if self.ocr_loading {
            "正在识别图中文字...".to_string()
        } else if let Some(err) = &self.ocr_error {
            format!(
                "识别失败：{err}\n\n排查建议：\n1. 打开托盘「设置中心 → 文字识别」\n2. 勾选「自动回退至 Windows 原生 OCR」或切换为其他 OCR 引擎"
            )
        } else if self.source_full_text.trim().is_empty() {
            "未在选区内识别到文字。".to_string()
        } else {
            self.source_full_text.clone()
        }
    }

    pub(crate) fn status_info(&self) -> (String, bool) {
        if self.ocr_loading {
            (
                format!(
                    "正在识别图中文字{}",
                    "·".repeat((self.loading_frame % 4 + 1) as usize)
                ),
                false,
            )
        } else if let Some(err) = &self.ocr_error {
            (format!("识别失败：{err}"), true)
        } else if self.lines.is_empty() {
            ("未在截图中识别到文字".to_string(), false)
        } else {
            (
                format!("已识别 {} 行 · 拖拽划选原图文字即可复制", self.lines.len()),
                false,
            )
        }
    }
}

/// 当主题模式或系统深浅色切换时，同步刷新所有已打开的文字识别窗口。
pub fn refresh_theme_if_open() {
    crate::settings_ui::refresh_ocr_theme_if_open();
}

/// 返回当前处于打开状态的文字识别窗口数量。
pub fn active_count() -> usize {
    crate::settings_ui::ocr_active_count()
}

/// 打开「左：原图划选复制 / 右：识别原文」Slint 交互窗口。
pub fn spawn_ocr_window(frame: CapturedFrame, ocr_config: OcrConfig) -> Result<(), PlatformError> {
    let id = NEXT_OCR_ID.fetch_add(1, Ordering::Relaxed);
    crate::settings_ui::open_ocr_window(crate::settings_ui::OcrOpenRequest {
        id,
        frame,
        ocr_config,
    })
}
