//! macOS 录屏音频：ScreenCaptureKit 系统声音 + AVCapture 麦克风，写入 AVAssetWriter 的独立音轨。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAuthorizationStatus, AVCaptureAudioDataOutput,
    AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureConnection, AVCaptureDevice,
    AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession, AVMediaTypeAudio,
};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSObject, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamOutput,
    SCStreamOutputType, SCWindow,
};
use tracing::warn;

const START_TIMEOUT: Duration = Duration::from_secs(5);
const WRITER_WAIT_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub(super) struct AudioTrack {
    input: Retained<AVAssetWriterInput>,
    state: Mutex<TrackState>,
    failed_logged: AtomicBool,
}

#[derive(Debug)]
struct TrackState {
    base: Option<CMTime>,
    finished: bool,
}

// AVAssetWriterInput 支持在其输入队列/回调线程中实时 append，与创建它的线程不同。
unsafe impl Send for AudioTrack {}
unsafe impl Sync for AudioTrack {}

impl AudioTrack {
    pub(super) unsafe fn new(writer: &AVAssetWriter) -> Result<Arc<Self>, String> {
        let media_type = unsafe { AVMediaTypeAudio }.ok_or("AVMediaTypeAudio unavailable")?;
        let k_format = NSString::from_str("AVFormatIDKey");
        let k_rate = NSString::from_str("AVSampleRateKey");
        let k_channels = NSString::from_str("AVNumberOfChannelsKey");
        let k_bitrate = NSString::from_str("AVEncoderBitRateKey");
        // kAudioFormatMPEG4AAC = 'aac '
        let format = NSNumber::new_u32(0x6161_6320);
        let rate = NSNumber::new_u32(48_000);
        let channels = NSNumber::new_i32(2);
        let bitrate = NSNumber::new_u32(128_000);

        let keys: [&NSString; 4] = [&k_format, &k_rate, &k_channels, &k_bitrate];
        let format_obj: &AnyObject = &*(&*format as *const NSNumber as *const AnyObject);
        let rate_obj: &AnyObject = &*(&*rate as *const NSNumber as *const AnyObject);
        let channels_obj: &AnyObject = &*(&*channels as *const NSNumber as *const AnyObject);
        let bitrate_obj: &AnyObject = &*(&*bitrate as *const NSNumber as *const AnyObject);
        let objects: [&AnyObject; 4] = [format_obj, rate_obj, channels_obj, bitrate_obj];
        let settings = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &objects);

        let input = AVAssetWriterInput::initWithMediaType_outputSettings(
            AVAssetWriterInput::alloc(),
            media_type,
            Some(&settings),
        );
        input.setExpectsMediaDataInRealTime(true);
        if !writer.canAddInput(&input) {
            return Err("AVAssetWriter cannot add audio input".into());
        }
        writer.addInput(&input);
        Ok(Arc::new(Self {
            input,
            state: Mutex::new(TrackState {
                base: None,
                finished: false,
            }),
            failed_logged: AtomicBool::new(false),
        }))
    }

    pub(super) fn push(&self, sample: &CMSampleBuffer) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.finished {
            return;
        }
        let pts = unsafe { sample.presentation_time_stamp() };
        if pts.timescale <= 0 || (pts.flags.0 & CMTimeFlags::Valid.0) == 0 {
            return;
        }
        let adjusted = match state.base {
            Some(base) => unsafe { pts.subtract(base) },
            None => {
                state.base = Some(pts);
                unsafe { CMTime::new(0, pts.timescale) }
            }
        };
        let adjusted = if adjusted.value < 0 {
            unsafe { CMTime::new(0, adjusted.timescale.max(1)) }
        } else {
            adjusted
        };
        if unsafe { sample.set_output_presentation_time_stamp(adjusted) } != 0 {
            return;
        }

        let deadline = Instant::now() + WRITER_WAIT_TIMEOUT;
        while unsafe { !self.input.isReadyForMoreMediaData() } {
            if Instant::now() >= deadline {
                if !self.failed_logged.swap(true, Ordering::Relaxed) {
                    warn!("macOS 录屏音频写入超时，丢弃一个音频样本");
                }
                return;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let ok = unsafe { self.input.appendSampleBuffer(sample) };
        if !ok && !self.failed_logged.swap(true, Ordering::Relaxed) {
            warn!("macOS 录屏音频样本写入失败");
        }
    }

    pub(super) fn finish(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.finished {
            return;
        }
        state.finished = true;
        unsafe { self.input.markAsFinished() };
    }
}

#[derive(Debug)]
struct SystemOutputIvars {
    track: Arc<AudioTrack>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RustShotSystemAudioOutput"]
    #[ivars = SystemOutputIvars]
    struct SystemAudioOutput;

    unsafe impl NSObjectProtocol for SystemAudioOutput {}

    unsafe impl SCStreamOutput for SystemAudioOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        #[allow(non_snake_case)]
        unsafe fn stream_didOutputSampleBuffer_ofType(
            &self,
            _stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            of_type: SCStreamOutputType,
        ) {
            if of_type == SCStreamOutputType::Audio {
                self.ivars().track.push(sample_buffer);
            }
        }
    }
);

impl SystemAudioOutput {
    fn new(track: Arc<AudioTrack>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(SystemOutputIvars { track });
        unsafe { msg_send![super(this), init] }
    }
}

pub(super) struct SystemAudioCapture {
    stream: Retained<SCStream>,
    _output: Retained<SystemAudioOutput>,
    _queue: Retained<DispatchQueue>,
}

impl SystemAudioCapture {
    pub(super) fn start(track: Arc<AudioTrack>) -> Result<Self, String> {
        let content = shareable_content()?;
        let display = unsafe { content.displays().firstObject() }
            .ok_or("ScreenCaptureKit returned no display")?;
        let excluded: Vec<Retained<SCWindow>> = Vec::new();
        let excluded = NSArray::from_retained_slice(&excluded);
        let queue = DispatchQueue::new("RustShotSystemAudio", DispatchQueueAttr::SERIAL);
        let output = SystemAudioOutput::new(track);

        unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &excluded,
            );
            let configuration = SCStreamConfiguration::new();
            configuration.setWidth(2);
            configuration.setHeight(2);
            configuration.setCapturesAudio(true);
            configuration.setExcludesCurrentProcessAudio(true);
            configuration.setSampleRate(48_000);
            configuration.setChannelCount(2);

            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &configuration,
                None,
            );
            let delegate: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*output);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    delegate,
                    SCStreamOutputType::Audio,
                    Some(&queue),
                )
                .map_err(|err| err.localizedDescription().to_string())?;

            let (tx, rx) = sync_channel::<Result<(), String>>(1);
            let handler = RcBlock::new(move |err: *mut NSError| {
                let result = if err.is_null() {
                    Ok(())
                } else {
                    Err((*err).localizedDescription().to_string())
                };
                let _ = tx.send(result);
            });
            stream.startCaptureWithCompletionHandler(Some(&handler));
            match rx.recv_timeout(START_TIMEOUT) {
                Ok(Ok(())) => {}
                Ok(Err(err)) => return Err(format!("系统音频采集启动失败: {err}")),
                Err(_) => return Err("系统音频采集启动超时".into()),
            }

            Ok(Self {
                stream,
                _output: output,
                _queue: queue.into(),
            })
        }
    }

    pub(super) fn stop(&self) {
        let (tx, rx) = sync_channel::<()>(1);
        let handler = RcBlock::new(move |_: *mut NSError| {
            let _ = tx.send(());
        });
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&handler)) };
        let _ = rx.recv_timeout(START_TIMEOUT);
    }
}

#[derive(Debug)]
struct MicOutputIvars {
    track: Arc<AudioTrack>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RustShotMicAudioOutput"]
    #[ivars = MicOutputIvars]
    struct MicAudioOutput;

    unsafe impl NSObjectProtocol for MicAudioOutput {}

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for MicAudioOutput {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        #[allow(non_snake_case)]
        unsafe fn captureOutput_didOutputSampleBuffer_fromConnection(
            &self,
            _output: &AVCaptureOutput,
            sample_buffer: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            self.ivars().track.push(sample_buffer);
        }
    }
);

impl MicAudioOutput {
    fn new(track: Arc<AudioTrack>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(MicOutputIvars { track });
        unsafe { msg_send![super(this), init] }
    }
}

pub(super) struct MicCapture {
    session: Retained<AVCaptureSession>,
    _output: Retained<AVCaptureAudioDataOutput>,
    _delegate: Retained<MicAudioOutput>,
    _queue: Retained<DispatchQueue>,
    _input: Retained<AVCaptureDeviceInput>,
}

impl MicCapture {
    pub(super) fn start(track: Arc<AudioTrack>) -> Result<Self, String> {
        if !microphone_authorized() {
            return Err("未获得麦克风权限（可在系统设置 → 隐私与安全性 → 麦克风中开启）".into());
        }
        let media_type = unsafe { AVMediaTypeAudio }.ok_or("AVMediaTypeAudio unavailable")?;
        unsafe {
            let device = AVCaptureDevice::defaultDeviceWithMediaType(media_type)
                .ok_or("未找到麦克风设备")?;
            let input =
                AVCaptureDeviceInput::initWithDevice_error(AVCaptureDeviceInput::alloc(), &device)
                    .map_err(|err| format!("麦克风输入打开失败: {}", err.localizedDescription()))?;
            let output = AVCaptureAudioDataOutput::new();
            let queue = DispatchQueue::new("RustShotMicrophone", DispatchQueueAttr::SERIAL);
            let delegate = MicAudioOutput::new(track);
            let delegate_proto: &ProtocolObject<dyn AVCaptureAudioDataOutputSampleBufferDelegate> =
                ProtocolObject::from_ref(&*delegate);
            output.setSampleBufferDelegate_queue(Some(delegate_proto), Some(&queue));

            // 统一为 48kHz 双声道 32-bit float LPCM，与另一条音频轨一致。
            let k_format = NSString::from_str("AVFormatIDKey");
            let k_rate = NSString::from_str("AVSampleRateKey");
            let k_channels = NSString::from_str("AVNumberOfChannelsKey");
            let k_bits = NSString::from_str("AVLinearPCMBitDepthKey");
            let k_float = NSString::from_str("AVLinearPCMIsFloatKey");
            let k_big = NSString::from_str("AVLinearPCMIsBigEndianKey");
            let k_non_interleaved = NSString::from_str("AVLinearPCMIsNonInterleaved");
            let format = NSNumber::new_u32(0x6c70_636d); // kAudioFormatLinearPCM
            let rate = NSNumber::new_u32(48_000);
            let channels = NSNumber::new_i32(2);
            let bits = NSNumber::new_u32(32);
            let is_float = NSNumber::new_bool(true);
            let is_big = NSNumber::new_bool(false);
            let is_non_interleaved = NSNumber::new_bool(false);
            let keys: [&NSString; 7] = [
                &k_format,
                &k_rate,
                &k_channels,
                &k_bits,
                &k_float,
                &k_big,
                &k_non_interleaved,
            ];
            let fmt_obj: &AnyObject = &*(&*format as *const NSNumber as *const AnyObject);
            let rate_obj: &AnyObject = &*(&*rate as *const NSNumber as *const AnyObject);
            let ch_obj: &AnyObject = &*(&*channels as *const NSNumber as *const AnyObject);
            let bits_obj: &AnyObject = &*(&*bits as *const NSNumber as *const AnyObject);
            let float_obj: &AnyObject = &*(&*is_float as *const NSNumber as *const AnyObject);
            let big_obj: &AnyObject = &*(&*is_big as *const NSNumber as *const AnyObject);
            let ni_obj: &AnyObject =
                &*(&*is_non_interleaved as *const NSNumber as *const AnyObject);
            let objects: [&AnyObject; 7] = [
                fmt_obj, rate_obj, ch_obj, bits_obj, float_obj, big_obj, ni_obj,
            ];
            let settings = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &objects);
            output.setAudioSettings(Some(&settings));

            let session = AVCaptureSession::new();
            if !session.canAddInput(&input) {
                return Err("AVCaptureSession cannot add microphone input".into());
            }
            session.addInput(&input);
            if !session.canAddOutput(&output) {
                return Err("AVCaptureSession cannot add microphone output".into());
            }
            session.addOutput(&output);
            session.startRunning();

            Ok(Self {
                session,
                _output: output,
                _delegate: delegate,
                _queue: queue.into(),
                _input: input,
            })
        }
    }

    pub(super) fn stop(&self) {
        unsafe { self.session.stopRunning() };
    }
}

fn microphone_authorized() -> bool {
    let Some(media_type) = (unsafe { AVMediaTypeAudio }) else {
        return false;
    };
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) };
    if status == AVAuthorizationStatus::Authorized {
        return true;
    }
    if status != AVAuthorizationStatus::NotDetermined {
        return false;
    }
    let (tx, rx) = sync_channel(1);
    let handler = RcBlock::new(move |granted: Bool| {
        let _ = tx.send(granted.as_bool());
    });
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media_type, &handler) };
    rx.recv_timeout(Duration::from_secs(15)).unwrap_or(false)
}

fn shareable_content() -> Result<Retained<SCShareableContent>, String> {
    let (tx, rx) = sync_channel::<Result<Retained<SCShareableContent>, String>>(1);
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let result = if !error.is_null() {
                Err(unsafe { (*error).localizedDescription().to_string() })
            } else if content.is_null() {
                Err("ScreenCaptureKit returned no shareable content".into())
            } else {
                Ok(unsafe { Retained::retain(content) }.expect("shareable content is not null"))
            };
            let _ = tx.send(result);
        },
    );
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    match rx.recv_timeout(START_TIMEOUT) {
        Ok(result) => result,
        Err(_) => Err("ScreenCaptureKit did not return shareable content in time".into()),
    }
}
