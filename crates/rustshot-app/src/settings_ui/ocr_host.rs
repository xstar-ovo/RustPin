//! Slint 文字识别窗口宿主模块。

use super::*;

pub(super) fn bgra_to_slint_image(w: u32, h: u32, bgra: &[u8]) -> slint::Image {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || bgra.len() < expected {
        return slint::Image::default();
    }
    // 直接写入 Slint 像素缓冲并使用无分支 u32 位运算交换 R/B，避免中间 Vec<u8> 与二次 memcpy。
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    let dst = buf.make_mut_bytes();
    for (src, out) in bgra[..expected]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        let px = u32::from_le_bytes(*src);
        let rgba = (px & 0x0000_FF00)
            | ((px & 0x00FF_0000) >> 16)
            | ((px & 0x0000_00FF) << 16)
            | 0xFF00_0000;
        *out = rgba.to_le_bytes();
    }
    slint::Image::from_rgba8(buf)
}

fn frame_to_slint_image(frame: &rustshot_core::CapturedFrame) -> slint::Image {
    bgra_to_slint_image(frame.width(), frame.height(), &frame.bgra)
}

fn sync_ocr_ui(win: &OcrWindow, st: &crate::ocr_ui::OcrState) {
    let title = if st.provider.is_empty() {
        "RustShot 文字识别 · 识别中...".to_string()
    } else {
        format!("RustShot 文字识别 · {}", st.provider)
    };
    win.set_window_title(title.into());
    win.set_has_words(st.has_words());
    win.set_has_source_text(!st.source_full_text.trim().is_empty());
    win.set_ocr_loading(st.ocr_loading);
    win.set_source_text(st.source_display_text().into());
    let (status_text, is_err) = st.status_info();
    win.set_status_text(status_text.into());
    win.set_status_is_error(is_err);
    win.set_toast_text(st.toast.unwrap_or("").into());
    win.set_copy_btn_label(st.copy_button_label().into());

    let word_boxes: Vec<OcrWordBox> = st
        .words
        .iter()
        .enumerate()
        .map(|(i, w)| OcrWordBox {
            nx: w.norm_bounds.x,
            ny: w.norm_bounds.y,
            nw: w.norm_bounds.w,
            nh: w.norm_bounds.h,
            selected: st.selected_words.get(i).copied().unwrap_or(false),
        })
        .collect();
    win.set_word_boxes(slint::ModelRc::new(slint::VecModel::from(word_boxes)));

    if let Some(dr) = st.drag_rect() {
        win.set_drag_visible(true);
        win.set_drag_nx(dr.x);
        win.set_drag_ny(dr.y);
        win.set_drag_nw(dr.w);
        win.set_drag_nh(dr.h);
    } else {
        win.set_drag_visible(false);
    }
}

fn ensure_ocr_loading_timer() {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let any_loading = ctx.ocr_wins.values().any(|s| s.state.borrow().ocr_loading);
        if any_loading {
            if !ctx.ocr_loading_timer.running() {
                ctx.ocr_loading_timer.start(
                    slint::TimerMode::Repeated,
                    std::time::Duration::from_millis(160),
                    || {
                        SLINT_CTX.with(|inner| {
                            let b = inner.borrow();
                            let Some(c) = b.as_ref() else {
                                return;
                            };
                            let mut still_loading = false;
                            for slot in c.ocr_wins.values() {
                                let mut st = slot.state.borrow_mut();
                                if st.ocr_loading {
                                    st.loading_frame = st.loading_frame.wrapping_add(1);
                                    still_loading = true;
                                    if let Some(w) = slot.win.upgrade() {
                                        let (txt, is_err) = st.status_info();
                                        w.set_status_text(txt.into());
                                        w.set_status_is_error(is_err);
                                    }
                                }
                            }
                            if !still_loading {
                                c.ocr_loading_timer.stop();
                            }
                        });
                    },
                );
            }
        } else {
            ctx.ocr_loading_timer.stop();
        }
    });
}

fn close_ocr_on_slint_thread(id: u64) {
    let removed = SLINT_CTX.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.ocr_wins.remove(&id))
    });
    if let Some(entry) = removed {
        if let Some(w) = entry.win.upgrade() {
            let _ = w.hide();
        }
        OCR_ACTIVE_COUNT.fetch_sub(1, Ordering::Relaxed);
        ensure_ocr_loading_timer();
        crate::memory::reclaim_after_transient_close();
    }
}

pub(super) fn open_ocr_on_slint_thread(req: OcrOpenRequest) {
    let id = req.id;
    let win = match OcrWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 OcrWindow 失败: {err}");
            OCR_ACTIVE_COUNT.fetch_sub(1, Ordering::Relaxed);
            return;
        }
    };

    let fw = req.frame.width();
    let fh = req.frame.height();
    let state_rc = std::rc::Rc::new(RefCell::new(crate::ocr_ui::OcrState::new(fw, fh)));

    // 根据原图与主屏逻辑尺寸设置舒适的初始窗口大小
    let img = frame_to_slint_image(&req.frame);
    win.set_source_image(img);
    win.set_img_src_w(fw.max(1) as f32);
    win.set_img_src_h(fh.max(1) as f32);
    win.set_dark_mode(theme::is_dark());
    let (init_w, init_h) = (
        (fw as f32 + 360.0).clamp(760.0, 1180.0),
        (fh as f32 + 110.0).clamp(460.0, 780.0),
    );
    win.window()
        .set_size(slint::WindowSize::Logical(slint::LogicalSize::new(
            init_w, init_h,
        )));

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_copy_selection(move || {
            let mut st = st_rc.borrow_mut();
            let text = st.selected_text();
            if !text.trim().is_empty() && write_text_to_clipboard(&text).is_ok() {
                st.toast = Some(st.copy_toast_label());
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text(st.toast.unwrap_or("").into());
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_copy_source(move || {
            let mut st = st_rc.borrow_mut();
            if !st.source_full_text.trim().is_empty()
                && write_text_to_clipboard(&st.source_full_text).is_ok()
            {
                st.toast = Some("已复制识别原文");
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text(st.toast.unwrap_or("").into());
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_drag_start(move |nx, ny| {
            let mut st = st_rc.borrow_mut();
            st.begin_drag(nx, ny);
            if let Some(w) = weak.upgrade() {
                sync_ocr_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_drag_move(move |nx, ny| {
            let mut st = st_rc.borrow_mut();
            st.move_drag(nx, ny);
            if let Some(w) = weak.upgrade() {
                sync_ocr_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_drag_end(move || {
            let mut st = st_rc.borrow_mut();
            st.end_drag();
            if let Some(w) = weak.upgrade() {
                sync_ocr_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_double_click_at(move |nx, ny| {
            let mut st = st_rc.borrow_mut();
            st.select_line_at(nx, ny);
            if let Some(w) = weak.upgrade() {
                sync_ocr_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_select_all(move || {
            let mut st = st_rc.borrow_mut();
            st.select_all();
            if let Some(w) = weak.upgrade() {
                sync_ocr_ui(&w, &st);
            }
        });
    }
    win.on_escape_pressed(move || {
        close_ocr_on_slint_thread(id);
    });
    win.window().on_close_requested(move || {
        close_ocr_on_slint_thread(id);
        slint::CloseRequestResponse::HideWindow
    });

    sync_ocr_ui(&win, &state_rc.borrow());
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.ocr_wins.insert(
                id,
                OcrSlot {
                    win: weak,
                    state: state_rc,
                },
            );
        }
    });
    let _ = win.show();
    ensure_ocr_loading_timer();

    let ocr_config = req.ocr_config;
    let frame_for_ocr = req.frame;
    thread::spawn(move || {
        let ocr = rustshot_ocr::OcrManager::new(ocr_config);
        let configured_name = ocr.active_engine().name().to_string();
        let (provider, result) = match ocr.recognize_with_provider(&frame_for_ocr) {
            Ok((res, used_provider)) => (used_provider, Ok(res)),
            Err(e) => (configured_name, Err(e.to_string())),
        };
        send_ui_cmd(UiCmd::OcrDone {
            id,
            provider,
            result,
        });
    });
}

pub(super) fn refresh_ocr_theme_on_slint_thread() {
    let dark = theme::is_dark();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            for entry in ctx.ocr_wins.values() {
                if let Some(win) = entry.win.upgrade() {
                    win.set_dark_mode(dark);
                }
            }
        }
    });
}

pub(super) fn handle_ocr_done(
    id: u64,
    provider: String,
    result: Result<rustshot_ocr::OcrResult, String>,
) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let Some(entry) = ctx.ocr_wins.get(&id) else {
            return;
        };
        let mut st = entry.state.borrow_mut();
        st.apply_ocr_result(provider, result);
        if let Some(w) = entry.win.upgrade() {
            sync_ocr_ui(&w, &st);
        }
    });
    ensure_ocr_loading_timer();
}
