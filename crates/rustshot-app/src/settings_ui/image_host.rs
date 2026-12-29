//! Slint 图像宿主共享转换：BGRA 像素流到 `slint::Image`。

pub(super) fn bgra_to_slint_image(w: u32, h: u32, bgra: &[u8]) -> slint::Image {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || bgra.len() < expected {
        return slint::Image::default();
    }
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    rustshot_core::copy_bgra_to_rgba_opaque(&bgra[..expected], buf.make_mut_bytes());
    slint::Image::from_rgba8(buf)
}

pub(super) fn premul_bgra_to_slint_image(w: u32, h: u32, premul_bgra: &[u8]) -> slint::Image {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || premul_bgra.len() < expected {
        return slint::Image::default();
    }
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    for (src, dst) in premul_bgra[..expected]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(buf.make_mut_bytes().as_chunks_mut::<4>().0.iter_mut())
    {
        *dst = [src[2], src[1], src[0], src[3]];
    }
    slint::Image::from_rgba8_premultiplied(buf)
}

pub(super) fn bgra_frame_to_slint_thumb(
    frame: &rustshot_core::CapturedFrame,
    max_w: usize,
    max_h: usize,
) -> slint::Image {
    let sw = frame.width() as usize;
    let sh = frame.height() as usize;
    let ratio = (max_w as f32 / sw.max(1) as f32)
        .min(max_h as f32 / sh.max(1) as f32)
        .min(1.0);
    let tw = ((sw as f32 * ratio).round() as usize).max(1);
    let th = ((sh as f32 * ratio).round() as usize).max(1);
    let mut rgba = vec![0u8; tw * th * 4];
    for y in 0..th {
        let sy = (y * sh / th).min(sh.saturating_sub(1));
        let src_row = sy * sw * 4;
        let dst_row = y * tw * 4;
        for x in 0..tw {
            let sx = (x * sw / tw).min(sw.saturating_sub(1));
            let s_off = src_row + sx * 4;
            let d_off = dst_row + x * 4;
            rgba[d_off] = frame.bgra[s_off + 2];
            rgba[d_off + 1] = frame.bgra[s_off + 1];
            rgba[d_off + 2] = frame.bgra[s_off];
            rgba[d_off + 3] = frame.bgra[s_off + 3];
        }
    }
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        &rgba, tw as u32, th as u32,
    );
    slint::Image::from_rgba8(buf)
}

#[cfg(test)]
mod tests {
    use super::{bgra_to_slint_image, premul_bgra_to_slint_image};

    #[test]
    fn converts_bgra_channels_and_alpha() {
        let bgra = [1u8, 2, 3, 0, 4, 5, 6, 7];
        let img = bgra_to_slint_image(2, 1, &bgra);
        assert_eq!((img.size().width, img.size().height), (2, 1));

        let premul = premul_bgra_to_slint_image(1, 2, &bgra);
        assert_eq!((premul.size().width, premul.size().height), (1, 2));
    }

    #[test]
    fn rejects_short_or_empty_buffers() {
        let img = bgra_to_slint_image(2, 2, &[0; 4]);
        assert_eq!((img.size().width, img.size().height), (0, 0));
        let img = premul_bgra_to_slint_image(0, 2, &[]);
        assert_eq!((img.size().width, img.size().height), (0, 0));
    }
}
