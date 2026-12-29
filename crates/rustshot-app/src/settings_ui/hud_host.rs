//! Slint 录屏键鼠提示透明浮窗宿主模块。
//!
//! 承载 [`HudOverlayWindow`]（无边框、置顶、全透明背景、逐像素预乘 RGBA 叠加），
//! 并在 Windows 10 2004+ 上启用 `WDA_EXCLUDEFROMCAPTURE` 以避免与后台视频帧烧录产生双影。

use rustshot_core::PhysicalRect;

use super::image_host::premul_bgra_to_slint_image;
use super::*;

pub(super) struct HudOverlaySlot {
    win: slint::Weak<HudOverlayWindow>,
    visible: bool,
    styled: bool,
    title: String,
}

pub(super) fn show_hud_overlay_on_slint_thread(rect: PhysicalRect, premul_bgra: Vec<u8>) {
    if rect.is_empty() {
        hide_hud_overlay_on_slint_thread();
        return;
    }
    let img = premul_bgra_to_slint_image(rect.width, rect.height, &premul_bgra);

    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.hud_overlay.as_ref())
            .and_then(|s| {
                s.win
                    .upgrade()
                    .map(|w| (w, s.visible, s.styled, s.title.clone()))
            })
    });

    if let Some((win, visible, styled, _title)) = existing {
        win.set_frame_image(img);
        win.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                rect.width.max(1),
                rect.height.max(1),
            )));
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(rect.x, rect.y),
        ));
        if !visible {
            let _ = win.show();
            let now_styled = if styled {
                true
            } else {
                let _ = hollow_frame_host::apply_passthrough_noactivate_styles(win.window(), true);
                true
            };
            SLINT_CTX.with(|slot| {
                if let Some(s) = slot
                    .borrow_mut()
                    .as_mut()
                    .and_then(|ctx| ctx.hud_overlay.as_mut())
                {
                    s.visible = true;
                    s.styled = now_styled;
                }
            });
        }
        return;
    }

    let win = match HudOverlayWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 HudOverlayWindow 失败: {err}");
            return;
        }
    };
    let title = "RustShot.RecordHudOverlay".to_string();
    win.set_win_title(title.clone().into());
    win.set_frame_image(img);
    win.window()
        .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            rect.width.max(1),
            rect.height.max(1),
        )));
    win.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(rect.x, rect.y),
    ));
    if let Err(err) = win.show() {
        error!("显示 HudOverlayWindow 失败: {err}");
        return;
    }
    let _ = hollow_frame_host::apply_passthrough_noactivate_styles(win.window(), true);
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.hud_overlay = Some(HudOverlaySlot {
                win: weak,
                visible: true,
                styled: true,
                title,
            });
        }
    });
}

pub(super) fn hide_hud_overlay_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        if let Some(s) = slot
            .borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.hud_overlay.as_mut())
        {
            if s.visible {
                if let Some(w) = s.win.upgrade() {
                    let _ = w.hide();
                }
                s.visible = false;
            }
        }
    });
}
