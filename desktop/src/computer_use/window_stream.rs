//! ScreenCaptureKit samples from one approved window. Retain only the latest frame.
use base64::{Engine, engine::general_purpose::STANDARD};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    AnyThread, DefinedClass, define_class,
    rc::{Retained, autoreleasepool},
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_core_image::{CIContext, CIImage};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSDictionary, NSError, NSOperatingSystemVersion, NSProcessInfo};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamErrorCode, SCStreamErrorDomain, SCStreamOutput, SCStreamOutputType, SCWindow,
};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

pub(super) fn access(request: bool) -> &'static str {
    if !NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
        majorVersion: 14,
        minorVersion: 0,
        patchVersion: 0,
    }) {
        return "unsupported";
    }
    if unsafe { CGPreflightScreenCaptureAccess() || (request && CGRequestScreenCaptureAccess()) } {
        "granted"
    } else {
        "permission_required"
    }
}

#[derive(Default)]
pub(super) struct Frames {
    state: Mutex<FrameState>,
}

#[derive(Default)]
struct FrameState {
    stopped: bool,
    latest: Option<(u64, String)>,
}

impl Frames {
    pub(super) fn stopped(&self) -> bool {
        self.state.lock().expect("preview frames").stopped
    }

    pub(super) fn read(&self, previous: Option<u64>) -> Option<(u64, Option<String>)> {
        let state = self.state.lock().expect("preview frames");
        let (index, jpeg) = state.latest.as_ref()?;
        Some((*index, (previous != Some(*index)).then(|| jpeg.clone())))
    }

    fn stop(&self) {
        let mut state = self.state.lock().expect("preview frames");
        state.stopped = true;
        state.latest = None;
    }
}

struct FrameSink {
    frames: Arc<Frames>,
    sequence: &'static std::sync::atomic::AtomicU64,
    context: Retained<CIContext>,
    on_user_stop: Box<dyn Fn() + Send + Sync>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = FrameSink]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    #[allow(non_snake_case)] // Method names come from the Objective-C protocol bindings.
    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn stream_didOutputSampleBuffer_ofType(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind == SCStreamOutputType::Screen {
                autoreleasepool(|_| self.ivars().receive(sample));
            }
        }
    }

    #[allow(non_snake_case)]
    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn stream_didStopWithError(&self, _stream: &SCStream, error: &NSError) {
            if error.code() == SCStreamErrorCode::UserStopped.0
                && &*error.domain() == unsafe { SCStreamErrorDomain }
            {
                (self.ivars().on_user_stop)();
            }
            self.ivars().frames.stop();
        }

        #[unsafe(method(streamDidBecomeInactive:))]
        unsafe fn streamDidBecomeInactive(&self, _stream: &SCStream) {
            self.ivars().frames.stop();
        }
    }
);

impl FrameSink {
    fn receive(&self, sample: &CMSampleBuffer) {
        let Some(jpeg) = self.encode(sample) else {
            return;
        };
        let mut state = self.frames.state.lock().expect("preview frames");
        if !state.stopped {
            let index = self
                .sequence
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            state.latest = Some((index, jpeg));
        }
    }

    fn encode(&self, sample: &CMSampleBuffer) -> Option<String> {
        unsafe {
            let pixels = sample.image_buffer()?;
            let image = CIImage::imageWithCVImageBuffer(&pixels);
            let image = self
                .context
                .createCGImage_fromRect(&image, image.extent())?;
            let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
            let jpeg = bitmap.representationUsingType_properties(
                NSBitmapImageFileType::JPEG,
                &NSDictionary::new(),
            )?;
            Some(STANDARD.encode(jpeg.to_vec()))
        }
    }
}

pub(super) struct WindowStream {
    stream: Retained<SCStream>,
    _output: Retained<Output>,
    pub(super) frames: Arc<Frames>,
}

impl WindowStream {
    pub(super) fn start(
        window: &SCWindow,
        sequence: &'static std::sync::atomic::AtomicU64,
        on_user_stop: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        let config = configuration(window)?;
        let frames = Arc::new(Frames::default());
        unsafe {
            let output: Retained<Output> = objc2::msg_send![
                super(Output::alloc().set_ivars(FrameSink {
                    frames: frames.clone(),
                    sequence,
                    context: CIContext::context(),
                    on_user_stop: Box::new(on_user_stop),
                })),
                init
            ];
            let filter =
                SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), window);
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                Some(ProtocolObject::from_ref(&*output)),
            );
            let queue = DispatchQueue::new("com.artec.clat.window-preview", None);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .ok()?;
            let on_error = frames.clone();
            let started = RcBlock::new(move |error: *mut NSError| {
                if !error.is_null() {
                    on_error.stop();
                }
            });
            stream.startCaptureWithCompletionHandler(Some(&started));
            Some(Self {
                stream,
                _output: output,
                frames,
            })
        }
    }
}

impl Drop for WindowStream {
    fn drop(&mut self) {
        self.frames.stop();
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

pub(super) fn find_window(pid: i32) -> Option<Retained<SCWindow>> {
    let (send, receive) = mpsc::sync_channel(1);
    // SCWindow is an immutable description; publish the selected retained window
    // to the capture worker through the synchronized handoff below.
    let completion = RcBlock::new(move |content: *mut SCShareableContent, _: *mut NSError| {
        let window = autoreleasepool(|_| unsafe {
            let windows = content.as_ref()?.windows();
            let mut matches = windows.iter().filter(|window| {
                window.windowLayer() == 0
                    && window.isOnScreen()
                    && window
                        .owningApplication()
                        .is_some_and(|app| app.processID() == pid)
            });
            let window = matches.next()?;
            matches
                .next()
                .is_none()
                .then_some(WindowDescription(window))
        });
        let _ = send.try_send(window);
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &completion,
        );
    }
    receive
        .recv_timeout(Duration::from_millis(650))
        .ok()
        .flatten()
        .map(|window| window.0)
}

struct WindowDescription(Retained<SCWindow>);
// The immutable window description can be used to create a filter on any thread.
unsafe impl Send for WindowDescription {}

fn configuration(window: &SCWindow) -> Option<Retained<SCStreamConfiguration>> {
    unsafe {
        let frame = window.frame();
        let (width, height) = (frame.size.width, frame.size.height);
        if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
            return None;
        }
        let scale = (640. / width.max(height)).min(1.);
        let config = SCStreamConfiguration::new();
        config.setWidth((width * scale).round().max(1.) as usize);
        config.setHeight((height * scale).round().max(1.) as usize);
        config.setMinimumFrameInterval(CMTime::new(1, 15));
        config.setQueueDepth(3);
        config.setShowsCursor(false);
        config.setIgnoreShadowsSingleWindow(true);
        Some(config)
    }
}
