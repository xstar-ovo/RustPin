//! 截图蒙层内原图 OCR 叠加层渲染：扫描加载动画、原图文字块框选高亮与迷你操作条 `[ 复制 | × ]`。

use rustshot_core::{PhysicalRect, Rgba};

use crate::session::{OcrChipAction, OcrOverlayMode, OcrOverlayState};
use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{self, ACCENT};

use super::surface::Surface;
use super::{push_clamped, shadow_bounds};

pub(super) fn collect_ocr_overlay_bounds(
    ocr: &OcrOverlayState,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    if !ocr.is_active() {
        return;
    }
    if ocr.selection.intersect(&mb).is_some() {
        let local_sel = PhysicalRect::new(
            ocr.selection.x - mb.x,
            ocr.selection.y - mb.y,
            ocr.selection.width,
            ocr.selection.height,
        );
        push_clamped(out, shadow_bounds(local_sel, 8), mon_local);
    }
    if let Some(layout) = ocr.chip_bar_layout(mb, scale) {
        let lr = PhysicalRect::new(
            layout.bar_rect.x - mb.x,
            layout.bar_rect.y - mb.y,
            layout.bar_rect.width,
            layout.bar_rect.height,
        );
        push_clamped(
            out,
            shadow_bounds(lr, (3.5 * scale).round() as i32),
            mon_local,
        );
    }
}

pub(super) fn draw_ocr_overlay(
    surface: &mut Surface<'_>,
    ocr: &OcrOverlayState,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    if !ocr.is_active() {
        return;
    }
    let pal = theme::palette();

    match ocr.mode {
        OcrOverlayMode::Hidden => return,
        OcrOverlayMode::LoadingOcr => {
            if ocr.selection.intersect(&mb).is_none() {
                return;
            }
            let local_sel = PhysicalRect::new(
                ocr.selection.x - mb.x,
                ocr.selection.y - mb.y,
                ocr.selection.width,
                ocr.selection.height,
            );
            // 柔和遮罩
            surface.fill_rect(
                local_sel.x,
                local_sel.y,
                local_sel.width as i32,
                local_sel.height as i32,
                Rgba::new(0x0F, 0x17, 0x2A, 0x26),
            );
            // 连续循环滚动扫描光带（仅用光带表达识别中，不额外显示遮挡文字的提示胶囊）
            let sel_h = local_sel.height.max(1) as i32;
            let trail_h = (56.0 * scale).round().max(18.0) as i32;
            let head = (ocr.anim_phase * sel_h as f32).round() as i32;
            for step in 0..trail_h {
                let rel_y = (head - step).rem_euclid(sel_h);
                let t = 1.0 - step as f32 / trail_h as f32;
                let a = (t * t * 115.0).round() as u8;
                if a == 0 {
                    continue;
                }
                surface.fill_rect(
                    local_sel.x,
                    local_sel.y + rel_y,
                    local_sel.width as i32,
                    1,
                    Rgba { a, ..ACCENT },
                );
            }
            let line_h = (2.0 * scale).round().max(2.0) as i32;
            for dy in 0..line_h {
                let rel_y = (head + dy).rem_euclid(sel_h);
                surface.fill_rect(
                    local_sel.x,
                    local_sel.y + rel_y,
                    local_sel.width as i32,
                    1,
                    ACCENT,
                );
            }
            return;
        }
        OcrOverlayMode::Source => {
            for (i, word) in ocr.words.iter().enumerate() {
                if word.global_bounds.intersect(&mb).is_none() {
                    continue;
                }
                let lr = PhysicalRect::new(
                    word.global_bounds.x - mb.x,
                    word.global_bounds.y - mb.y,
                    word.global_bounds.width,
                    word.global_bounds.height,
                );
                let is_sel = ocr.selected_words.get(i).copied().unwrap_or(false);
                let is_hov = ocr.hovered_word == Some(i);
                if is_sel {
                    surface.fill_rounded_rect(lr, 3.0 * scale, Rgba { a: 0x62, ..ACCENT });
                    surface.stroke_rounded_rect(lr, 3.0 * scale, 1.0, Rgba { a: 0xB8, ..ACCENT });
                } else if is_hov {
                    surface.fill_rounded_rect(lr, 3.0 * scale, Rgba { a: 0x26, ..ACCENT });
                    surface.stroke_rounded_rect(lr, 3.0 * scale, 1.0, Rgba { a: 0x99, ..ACCENT });
                } else {
                    surface.stroke_rounded_rect(lr, 3.0 * scale, 1.0, Rgba { a: 0x44, ..ACCENT });
                }
            }
        }
    }

    // 拖拽框选橡皮筋
    if let (Some(a), Some(b)) = (ocr.drag_anchor, ocr.drag_current) {
        let drag_rc = PhysicalRect::from_points(a, b);
        if (drag_rc.width > 3 || drag_rc.height > 3) && drag_rc.intersect(&mb).is_some() {
            let lr = PhysicalRect::new(
                drag_rc.x - mb.x,
                drag_rc.y - mb.y,
                drag_rc.width,
                drag_rc.height,
            );
            surface.stroke_rounded_rect(lr, 2.0, 1.0, ACCENT);
        }
    }

    // 迷你操作条：[ 复制 | × ]
    if let Some(layout) = ocr.chip_bar_layout(mb, scale) {
        let bar_l = PhysicalRect::new(
            layout.bar_rect.x - mb.x,
            layout.bar_rect.y - mb.y,
            layout.bar_rect.width,
            layout.bar_rect.height,
        );
        let r = 8.0 * scale;
        surface.draw_soft_shadow(bar_l, r, (3.0 * scale).round() as i32);
        surface.fill_rounded_rect(bar_l, r, pal.toolbar_bg);
        surface.stroke_rounded_rect(bar_l, r, 1.0, pal.border);

        for (act, label, gr) in layout.buttons {
            let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
            let hovered = ocr.hovered_chip == Some(act);
            if hovered {
                surface.fill_rounded_rect(lr, 6.0 * scale, pal.hover);
            }
            let fg = if act == OcrChipAction::Close && hovered {
                crate::theme::DANGER
            } else {
                pal.text
            };
            texts.push(TextRun {
                x: lr.x,
                y: lr.y,
                width: lr.width as i32,
                height: lr.height as i32,
                text: label.into(),
                style: TextStyle::UiCaption,
                align: TextAlign::Center,
                color: fg,
            });
        }
    }
}
