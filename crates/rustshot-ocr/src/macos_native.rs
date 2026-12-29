use std::ffi::CStr;
use std::ptr;

use objc2::msg_send;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSData, NSDictionary};
use rustshot_core::{CapturedFrame, PhysicalRect};

use crate::{OcrEngine, OcrError, OcrLine, OcrProviderKind, OcrResult};

/// macOS 系统原生离线 OCR（Vision `VNRecognizeTextRequest`）。
pub struct MacosVisionOcrEngine;

impl MacosVisionOcrEngine {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MacosVisionOcrEngine {
    fn default() -> Self {
        Self::new()
    }
}

fn encode_png(frame: &CapturedFrame) -> Result<Vec<u8>, OcrError> {
    let width = frame.width();
    let height = frame.height();
    let expected = width as usize * height as usize * 4;
    if frame.bgra.len() < expected {
        return Err(OcrError::InvalidImage("BGRA 缓冲区长度不足".into()));
    }

    let mut rgba = Vec::with_capacity(expected);
    for px in frame.bgra[..expected].as_chunks::<4>().0 {
        rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| OcrError::Failed(format!("编码 PNG 失败: {e}")))?;
        writer
            .write_image_data(&rgba)
            .map_err(|e| OcrError::Failed(format!("写入 PNG 失败: {e}")))?;
    }
    Ok(out)
}

impl OcrEngine for MacosVisionOcrEngine {
    fn kind(&self) -> OcrProviderKind {
        OcrProviderKind::LocalOcr
    }

    fn name(&self) -> &'static str {
        "macOS 系统原生 OCR (Vision)"
    }

    fn is_available(&self) -> bool {
        AnyClass::get(c"VNRecognizeTextRequest").is_some()
            && AnyClass::get(c"VNImageRequestHandler").is_some()
    }

    fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        if frame.width() == 0 || frame.height() == 0 || frame.bgra.is_empty() {
            return Err(OcrError::InvalidImage("图像尺寸为空".into()));
        }
        let png_bytes = encode_png(frame)?;
        let w = frame.width();
        let h = frame.height();
        let result = autoreleasepool(|_| unsafe { recognize_png(&png_bytes, w, h) });
        let mut lines = result?;
        lines.sort_by_key(|line| (line.bounds.y, line.bounds.x));
        Ok(OcrResult { lines })
    }
}

unsafe fn recognize_png(bytes: &[u8], img_w: u32, img_h: u32) -> Result<Vec<OcrLine>, OcrError> {
    let request_cls = AnyClass::get(c"VNRecognizeTextRequest")
        .ok_or_else(|| OcrError::Unavailable("当前系统缺少 Vision 框架".into()))?;
    let handler_cls = AnyClass::get(c"VNImageRequestHandler")
        .ok_or_else(|| OcrError::Unavailable("当前系统缺少 Vision 框架".into()))?;

    let data: Retained<NSData> =
        NSData::dataWithBytes_length(bytes.as_ptr().cast(), bytes.len() as _);
    let options: Retained<NSDictionary> = NSDictionary::new();

    let request_alloc: *mut AnyObject = msg_send![request_cls, alloc];
    if request_alloc.is_null() {
        return Err(OcrError::Failed("创建 Vision 请求失败".into()));
    }
    let request: *mut AnyObject = msg_send![request_alloc, init];
    if request.is_null() {
        return Err(OcrError::Failed("初始化 Vision 请求失败".into()));
    }
    // VNRequestTextRecognitionLevelAccurate = 0
    let _: () = msg_send![request, setRecognitionLevel: 0isize];
    let _: () = msg_send![request, setUsesLanguageCorrection: true];

    let array_cls =
        AnyClass::get(c"NSArray").ok_or_else(|| OcrError::Unavailable("缺少 NSArray".into()))?;
    let requests: *mut AnyObject = msg_send![array_cls, arrayWithObject: request];

    let handler_alloc: *mut AnyObject = msg_send![handler_cls, alloc];
    if handler_alloc.is_null() {
        return Err(OcrError::Failed("创建 Vision 图像处理器失败".into()));
    }
    let handler: *mut AnyObject = msg_send![
        handler_alloc,
        initWithData: Retained::as_ptr(&data) as *mut AnyObject,
        options: Retained::as_ptr(&options) as *mut AnyObject
    ];
    if handler.is_null() {
        return Err(OcrError::Failed("初始化 Vision 图像处理器失败".into()));
    }

    let mut error: *mut AnyObject = ptr::null_mut();
    let ok: bool = msg_send![handler, performRequests: requests, error: &mut error];
    if !ok {
        let detail = if error.is_null() {
            "未知错误".to_string()
        } else {
            let desc: *mut AnyObject = msg_send![error, localizedDescription];
            if desc.is_null() {
                "未知错误".to_string()
            } else {
                let utf8: *const std::ffi::c_char = msg_send![desc, UTF8String];
                if utf8.is_null() {
                    "未知错误".to_string()
                } else {
                    CStr::from_ptr(utf8).to_string_lossy().into_owned()
                }
            }
        };
        return Err(OcrError::Failed(format!("Vision OCR 失败: {detail}")));
    }

    let results: *mut AnyObject = msg_send![request, results];
    if results.is_null() {
        return Ok(Vec::new());
    }
    let count: usize = msg_send![results, count];
    let mut lines = Vec::new();

    for i in 0..count {
        let obs: *mut AnyObject = msg_send![results, objectAtIndex: i];
        if obs.is_null() {
            continue;
        }
        let candidates: *mut AnyObject = msg_send![obs, topCandidates: 1usize];
        if candidates.is_null() {
            continue;
        }
        let cand_count: usize = msg_send![candidates, count];
        if cand_count == 0 {
            continue;
        }
        let cand: *mut AnyObject = msg_send![candidates, objectAtIndex: 0usize];
        if cand.is_null() {
            continue;
        }
        let text_obj: *mut AnyObject = msg_send![cand, string];
        if text_obj.is_null() {
            continue;
        }
        let utf8: *const std::ffi::c_char = msg_send![text_obj, UTF8String];
        if utf8.is_null() {
            continue;
        }
        let text = CStr::from_ptr(utf8).to_string_lossy().trim().to_string();
        if text.is_empty() {
            continue;
        }
        let rect: CGRect = msg_send![obs, boundingBox];
        let x = (rect.origin.x * img_w as f64).round() as i32;
        let y = ((1.0 - rect.origin.y - rect.size.height) * img_h as f64).round() as i32;
        let w = (rect.size.width * img_w as f64).round().max(1.0) as u32;
        let h = (rect.size.height * img_h as f64).round().max(1.0) as u32;
        lines.push(OcrLine {
            text,
            bounds: PhysicalRect {
                x: x.max(0),
                y: y.max(0),
                width: w,
                height: h,
            },
            words: Vec::new(),
        });
    }
    Ok(lines)
}
