//! macOS 原生 MP4 录制（AVAssetWriter + H.264，BGRA 帧直接送入像素缓冲区适配器）。

use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AllocAnyThread;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVAssetWriterStatus,
    AVFileTypeMPEG4, AVMediaTypeVideo, AVVideoCodecKey, AVVideoCodecTypeH264, AVVideoHeightKey,
    AVVideoWidthKey,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::CMTime;
use objc2_core_video::{
    kCVPixelFormatType_32BGRA, CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, CVReturn,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

use rustshot_core::CapturedFrame;
use tracing::warn;

use crate::audio::AudioSource;
use crate::audio_macos::{AudioTrack, MicCapture, SystemAudioCapture};

const TIMESCALE: i32 = 1000;

pub struct Mp4Recorder {
    writer: Option<Retained<AVAssetWriter>>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    width: u32,
    height: u32,
    pts_ms: i64,
    frame_count: usize,
    has_audio: bool,
    system_audio: Option<SystemAudioCapture>,
    mic_audio: Option<MicCapture>,
    audio_tracks: Vec<Arc<AudioTrack>>,
}

impl Mp4Recorder {
    pub fn create(
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
        audio: AudioSource,
    ) -> Result<Self, String> {
        let enc_w = (width & !1).max(2);
        let enc_h = (height & !1).max(2);
        let _fps = fps.clamp(5, 60);

        unsafe {
            let url_string = NSString::from_str(&path.to_string_lossy());
            let url = NSURL::fileURLWithPath(&url_string);
            let file_type = AVFileTypeMPEG4.ok_or("AVFileTypeMPEG4 unavailable")?;
            let writer =
                AVAssetWriter::initWithURL_fileType_error(AVAssetWriter::alloc(), &url, file_type)
                    .map_err(|err| {
                        format!("AVAssetWriter init failed: {}", err.localizedDescription())
                    })?;

            let codec = AVVideoCodecTypeH264.ok_or("AVVideoCodecTypeH264 unavailable")?;
            let width_num = NSNumber::new_u32(enc_w);
            let height_num = NSNumber::new_u32(enc_h);
            let width_obj: &AnyObject = &*(&*width_num as *const NSNumber as *const AnyObject);
            let height_obj: &AnyObject = &*(&*height_num as *const NSNumber as *const AnyObject);
            let codec_obj: &AnyObject = &*(codec as *const NSString as *const AnyObject);

            let keys: [&NSString; 3] = [
                AVVideoCodecKey.ok_or("AVVideoCodecKey unavailable")?,
                AVVideoWidthKey.ok_or("AVVideoWidthKey unavailable")?,
                AVVideoHeightKey.ok_or("AVVideoHeightKey unavailable")?,
            ];
            let objects: [&AnyObject; 3] = [codec_obj, width_obj, height_obj];
            let settings = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &objects);

            let media_type = AVMediaTypeVideo.ok_or("AVMediaTypeVideo unavailable")?;
            let input = AVAssetWriterInput::initWithMediaType_outputSettings(
                AVAssetWriterInput::alloc(),
                media_type,
                Some(&settings),
            );
            input.setExpectsMediaDataInRealTime(false);

            if !writer.canAddInput(&input) {
                return Err("AVAssetWriter cannot add video input".into());
            }
            writer.addInput(&input);

            let mut audio_tracks = Vec::new();
            let mut system_track = None;
            let mut mic_track = None;
            let wants_system = matches!(audio, AudioSource::System | AudioSource::Both);
            let wants_mic = matches!(audio, AudioSource::Microphone | AudioSource::Both);
            if wants_system {
                match AudioTrack::new(&writer) {
                    Ok(track) => {
                        system_track = Some(track.clone());
                        audio_tracks.push(track);
                    }
                    Err(err) => warn!("系统声音轨道创建失败，将仅录制视频: {err}"),
                }
            }
            if wants_mic {
                match AudioTrack::new(&writer) {
                    Ok(track) => {
                        mic_track = Some(track.clone());
                        audio_tracks.push(track);
                    }
                    Err(err) => warn!("麦克风轨道创建失败，将仅录制视频: {err}"),
                }
            }

            let adaptor = AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(
                &input,
                None,
            );

            if !writer.startWriting() {
                return Err(format!(
                    "AVAssetWriter startWriting failed: {}",
                    writer
                        .error()
                        .map(|e| e.localizedDescription().to_string())
                        .unwrap_or_else(|| "unknown error".into())
                ));
            }
            writer.startSessionAtSourceTime(CMTime::new(0, TIMESCALE));

            let system_audio =
                system_track.and_then(|track| match SystemAudioCapture::start(track) {
                    Ok(capture) => Some(capture),
                    Err(err) => {
                        warn!("系统声音采集启动失败: {err}");
                        None
                    }
                });
            let mic_audio = mic_track.and_then(|track| match MicCapture::start(track) {
                Ok(capture) => Some(capture),
                Err(err) => {
                    warn!("麦克风采集启动失败: {err}");
                    None
                }
            });
            let has_audio = system_audio.is_some() || mic_audio.is_some();

            Ok(Self {
                writer: Some(writer),
                input,
                adaptor,
                width: enc_w,
                height: enc_h,
                pts_ms: 0,
                frame_count: 0,
                has_audio,
                system_audio,
                mic_audio,
                audio_tracks,
            })
        }
    }

    pub fn frame_count(&self) -> usize {
        self.frame_count
    }

    pub fn has_audio(&self) -> bool {
        self.has_audio
    }

    pub fn set_paused(&self, _paused: bool) {}

    pub fn push_frame(&mut self, frame: &CapturedFrame, duration_ms: u32) -> Result<(), String> {
        if self.writer.is_none() {
            return Err("MP4 writer already finalized".into());
        }
        let src_w = frame.width() as usize;
        let src_h = frame.height() as usize;
        if src_w == 0 || src_h == 0 || frame.bgra.len() < src_w * src_h * 4 {
            return Err("invalid frame for MP4 encoding".into());
        }

        unsafe {
            let mut raw: *mut CVPixelBuffer = ptr::null_mut();
            let out = NonNull::new_unchecked(&mut raw as *mut *mut CVPixelBuffer);
            let status: CVReturn = CVPixelBufferCreate(
                None,
                self.width as usize,
                self.height as usize,
                kCVPixelFormatType_32BGRA,
                None,
                out,
            );
            if status != 0 || raw.is_null() {
                return Err(format!("CVPixelBufferCreate failed ({status})"));
            }
            let raw_nn = NonNull::new_unchecked(raw);
            let pixel_buffer = CFRetained::<CVPixelBuffer>::from_raw(raw_nn);

            let lock =
                CVPixelBufferLockBaseAddress(pixel_buffer.as_ref(), CVPixelBufferLockFlags(0));
            if lock != 0 {
                return Err(format!("CVPixelBuffer lock failed ({lock})"));
            }
            let dst_base = CVPixelBufferGetBaseAddress(pixel_buffer.as_ref()) as *mut u8;
            let dst_stride = CVPixelBufferGetBytesPerRow(pixel_buffer.as_ref());
            let copy_w = (self.width as usize).min(src_w);
            let copy_h = (self.height as usize).min(src_h);
            if dst_base.is_null() {
                CVPixelBufferUnlockBaseAddress(pixel_buffer.as_ref(), CVPixelBufferLockFlags(0));
                return Err("CVPixelBuffer base address is null".into());
            }
            for row in 0..copy_h {
                let src = frame.bgra.as_ptr().add(row * src_w * 4);
                let dst = dst_base.add(row * dst_stride);
                copy_bgra_row(src, dst, copy_w);
            }
            CVPixelBufferUnlockBaseAddress(pixel_buffer.as_ref(), CVPixelBufferLockFlags(0));

            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.input.isReadyForMoreMediaData() {
                if Instant::now() >= deadline {
                    return Err("AVAssetWriterInput not ready for more data".into());
                }
                thread::sleep(Duration::from_millis(1));
            }

            let pts = CMTime::new(self.pts_ms, TIMESCALE);
            if !self
                .adaptor
                .appendPixelBuffer_withPresentationTime(pixel_buffer.as_ref(), pts)
            {
                let message = self
                    .writer
                    .as_ref()
                    .and_then(|w| w.error())
                    .map(|e| e.localizedDescription().to_string())
                    .unwrap_or_else(|| "unknown AVAssetWriter error".into());
                return Err(format!("append pixel buffer failed: {message}"));
            }
        }

        self.pts_ms += duration_ms.clamp(10, 1000) as i64;
        self.frame_count += 1;
        Ok(())
    }

    #[allow(deprecated)]
    pub fn finish(mut self) -> Result<(), String> {
        let Some(writer) = self.writer.take() else {
            return Ok(());
        };
        if let Some(capture) = self.system_audio.take() {
            capture.stop();
        }
        if let Some(capture) = self.mic_audio.take() {
            capture.stop();
        }
        for track in &self.audio_tracks {
            track.finish();
        }
        unsafe {
            self.input.markAsFinished();
            if !writer.finishWriting() {
                let err = writer
                    .error()
                    .map(|e| e.localizedDescription().to_string())
                    .unwrap_or_else(|| "finishWriting failed".into());
                if writer.status() == AVAssetWriterStatus::Failed || !err.is_empty() {
                    return Err(format!("AVAssetWriter finish failed: {err}"));
                }
            }
        }
        Ok(())
    }
}

#[inline]
unsafe fn copy_bgra_row(src: *const u8, dst: *mut u8, pixels: usize) {
    ptr::copy_nonoverlapping(src, dst, pixels * 4);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustshot_core::PhysicalRect;

    #[test]
    fn writes_mp4_from_bgra_frames() {
        let path =
            std::env::temp_dir().join(format!("rustshot-recorder-test-{}.mp4", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut recorder = Mp4Recorder::create(&path, 64, 48, 30, AudioSource::None)
            .expect("create macos mp4 recorder");
        let frame = CapturedFrame {
            bounds: PhysicalRect::new(0, 0, 64, 48),
            bgra: vec![0x80; 64 * 48 * 4],
        };
        for _ in 0..3 {
            recorder.push_frame(&frame, 33).expect("push frame");
        }
        assert_eq!(recorder.frame_count(), 3);
        assert!(!recorder.has_audio());
        recorder.finish().expect("finish mp4");
        let meta = std::fs::metadata(&path).expect("output file exists");
        assert!(meta.len() > 500, "mp4 file too small: {}", meta.len());
        let _ = std::fs::remove_file(&path);
    }
}
