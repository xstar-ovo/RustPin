//! 截图蒙层内原图文字识别覆盖状态机（零 Win32 依赖，原图贴字交互）。

use std::time::Instant;

use rustshot_core::{PhysicalPoint, PhysicalRect};
use rustshot_ocr::OcrResult;

/// 原图 OCR 覆盖层模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrOverlayMode {
    Hidden,
    LoadingOcr,
    Source,
}

/// 浮动迷你操作条按钮标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrChipAction {
    Copy,
    Close,
}

/// 浮动迷你操作条几何布局（全局物理坐标）。
#[derive(Debug, Clone)]
pub struct OcrChipBarLayout {
    pub bar_rect: PhysicalRect,
    pub buttons: [(OcrChipAction, &'static str, PhysicalRect); 2],
}

/// 已映射到全局桌面坐标系的可选中词/块。
#[derive(Debug, Clone)]
pub struct OcrOverlayWord {
    pub line_idx: usize,
    pub text: String,
    pub global_bounds: PhysicalRect,
}

/// 截图蒙层原图 OCR 覆盖完整状态。
#[derive(Debug, Clone)]
pub struct OcrOverlayState {
    pub mode: OcrOverlayMode,
    pub selection: PhysicalRect,
    /// 0.0..1.0 扫描动画相位，由墙钟时间驱动持续滚动。
    pub anim_phase: f32,
    scan_started: Option<Instant>,
    pub revision: u64,
    pub words: Vec<OcrOverlayWord>,
    pub source_full_text: String,
    pub selected_words: Vec<bool>,
    pub hovered_word: Option<usize>,
    pub hovered_chip: Option<OcrChipAction>,
    pub drag_anchor: Option<PhysicalPoint>,
    pub drag_current: Option<PhysicalPoint>,
}

impl Default for OcrOverlayState {
    fn default() -> Self {
        Self {
            mode: OcrOverlayMode::Hidden,
            selection: PhysicalRect::default(),
            anim_phase: 0.0,
            scan_started: None,
            revision: 0,
            words: Vec::new(),
            source_full_text: String::new(),
            selected_words: Vec::new(),
            hovered_word: None,
            hovered_chip: None,
            drag_anchor: None,
            drag_current: None,
        }
    }
}

impl OcrOverlayState {
    pub fn is_active(&self) -> bool {
        self.mode != OcrOverlayMode::Hidden
    }

    pub fn is_loading(&self) -> bool {
        self.mode == OcrOverlayMode::LoadingOcr
    }

    pub fn is_ready(&self) -> bool {
        self.mode == OcrOverlayMode::Source
    }

    pub fn reset(&mut self) {
        let rev = self.revision.wrapping_add(1);
        *self = Self {
            revision: rev,
            ..Self::default()
        };
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn begin_ocr(&mut self, selection: PhysicalRect) {
        let rev = self.revision.wrapping_add(1);
        *self = Self {
            mode: OcrOverlayMode::LoadingOcr,
            selection,
            anim_phase: 0.0,
            scan_started: Some(Instant::now()),
            revision: rev,
            ..Self::default()
        };
    }

    pub fn apply_ocr_result(&mut self, res: OcrResult) -> bool {
        let full = res.full_text();
        if full.trim().is_empty() {
            self.reset();
            return false;
        }
        let ox = self.selection.x;
        let oy = self.selection.y;
        self.words.clear();
        for (line_idx, line) in res.lines.into_iter().enumerate() {
            if !line.words.is_empty() {
                for w in &line.words {
                    if w.bounds.width > 0 && w.bounds.height > 0 {
                        self.words.push(OcrOverlayWord {
                            line_idx,
                            text: w.text.clone(),
                            global_bounds: PhysicalRect::new(
                                ox + w.bounds.x,
                                oy + w.bounds.y,
                                w.bounds.width,
                                w.bounds.height,
                            ),
                        });
                    }
                }
            } else if line.bounds.width > 0 && line.bounds.height > 0 {
                self.words.push(OcrOverlayWord {
                    line_idx,
                    text: line.text.clone(),
                    global_bounds: PhysicalRect::new(
                        ox + line.bounds.x,
                        oy + line.bounds.y,
                        line.bounds.width,
                        line.bounds.height,
                    ),
                });
            }
        }
        self.source_full_text = full;
        self.selected_words = vec![false; self.words.len()];
        self.hovered_word = None;
        self.drag_anchor = None;
        self.drag_current = None;
        self.scan_started = None;
        self.mode = OcrOverlayMode::Source;
        self.bump_revision();
        true
    }

    /// 按真实墙钟时间推进连续循环滚动扫描动画（不受帧率波动或卡顿影响）。
    pub fn sync_anim(&mut self) {
        if !self.is_loading() {
            return;
        }
        let started = *self.scan_started.get_or_insert_with(Instant::now);
        const CYCLE_SECS: f32 = 1.15;
        self.anim_phase = (started.elapsed().as_secs_f32() / CYCLE_SECS).fract();
        self.bump_revision();
    }

    pub fn chip_bar_layout(&self, mb: PhysicalRect, scale: f32) -> Option<OcrChipBarLayout> {
        if !self.is_ready() || self.selection.is_empty() {
            return None;
        }
        let s = scale.clamp(1.0, 3.0);
        let pad_x = (6.0 * s).round() as i32;
        let pad_y = (4.0 * s).round() as i32;
        let gap = (4.0 * s).round() as i32;
        let btn_h = (26.0 * s).round() as i32;
        let w_copy = (44.0 * s).round() as i32;
        let w_close = (28.0 * s).round() as i32;
        let total_w = pad_x * 2 + w_copy + w_close + gap;
        let total_h = pad_y * 2 + btn_h;
        let margin = (8.0 * s).round() as i32;

        let x = self
            .selection
            .x
            .clamp(mb.x + 8, (mb.right() - total_w - 8).max(mb.x + 8));
        let y = if self.selection.y - margin - total_h >= mb.y + 8 {
            self.selection.y - margin - total_h
        } else {
            (self.selection.y + margin).min((mb.bottom() - total_h - 8).max(mb.y + 8))
        };

        let by = y + pad_y;
        let cx = x + pad_x;
        let r_copy = PhysicalRect::new(cx, by, w_copy as u32, btn_h as u32);
        let r_close = PhysicalRect::new(cx + w_copy + gap, by, w_close as u32, btn_h as u32);

        Some(OcrChipBarLayout {
            bar_rect: PhysicalRect::new(x, y, total_w as u32, total_h as u32),
            buttons: [
                (OcrChipAction::Copy, "复制", r_copy),
                (OcrChipAction::Close, "×", r_close),
            ],
        })
    }

    pub fn hit_chip(
        &self,
        pt: PhysicalPoint,
        mb: PhysicalRect,
        scale: f32,
    ) -> Option<OcrChipAction> {
        let layout = self.chip_bar_layout(mb, scale)?;
        layout
            .buttons
            .iter()
            .find(|(_, _, rc)| rc.contains(pt))
            .map(|(act, _, _)| *act)
    }

    pub fn hit_word(&self, pt: PhysicalPoint) -> Option<usize> {
        self.words.iter().enumerate().find_map(|(i, w)| {
            let b = w.global_bounds;
            PhysicalRect::new(b.x - 2, b.y - 2, b.width + 4, b.height + 4)
                .contains(pt)
                .then_some(i)
        })
    }

    pub fn update_hover(&mut self, pt: PhysicalPoint, mb: PhysicalRect, scale: f32) -> bool {
        if !self.is_ready() {
            return false;
        }
        let next_chip = self.hit_chip(pt, mb, scale);
        let next_word = if next_chip.is_some() {
            None
        } else {
            self.hit_word(pt)
        };
        if next_chip != self.hovered_chip || next_word != self.hovered_word {
            self.hovered_chip = next_chip;
            self.hovered_word = next_word;
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn begin_drag(&mut self, pt: PhysicalPoint) {
        if !self.is_ready() {
            return;
        }
        self.selected_words.fill(false);
        self.drag_anchor = Some(pt);
        self.drag_current = Some(pt);
        self.update_drag(pt);
    }

    pub fn update_drag(&mut self, pt: PhysicalPoint) {
        let Some(anchor) = self.drag_anchor else {
            return;
        };
        self.drag_current = Some(pt);
        let drag_rc = PhysicalRect::from_points(anchor, pt);
        let s_idx = self.hit_word(anchor);
        let e_idx = self.hit_word(pt);
        let range = match (s_idx, e_idx) {
            (Some(i), Some(j)) => Some(i.min(j)..=i.max(j)),
            _ => None,
        };
        for (i, sel) in self.selected_words.iter_mut().enumerate() {
            let in_range = range.as_ref().is_some_and(|r| r.contains(&i));
            let in_box = self.words[i].global_bounds.intersect(&drag_rc).is_some();
            *sel = in_range || in_box;
        }
        self.bump_revision();
    }

    pub fn end_drag(&mut self) -> bool {
        if self.drag_anchor.take().is_some() {
            self.drag_current = None;
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn double_click(&mut self, pt: PhysicalPoint) -> bool {
        if let Some(wi) = self.hit_word(pt) {
            let line_idx = self.words[wi].line_idx;
            for (i, sel) in self.selected_words.iter_mut().enumerate() {
                *sel = self.words[i].line_idx == line_idx;
            }
            self.bump_revision();
            return true;
        }
        false
    }

    pub fn select_all(&mut self) -> bool {
        if self.mode == OcrOverlayMode::Source {
            self.selected_words.fill(true);
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn has_selection(&self) -> bool {
        self.mode == OcrOverlayMode::Source && self.selected_words.iter().any(|&s| s)
    }

    pub fn selected_text(&self) -> String {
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

    pub fn copy_toast_label(&self) -> &'static str {
        if self.has_selection() {
            "已复制选中文字"
        } else {
            "已复制全部原文"
        }
    }
}
