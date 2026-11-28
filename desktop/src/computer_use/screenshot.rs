//! A one-shot capture of the only visible window owned by the approved process.
use block2::RcBlock;
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSDictionary, NSError, NSOperatingSystemVersion, NSProcessInfo};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use std::{sync::mpsc, time::Duration};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

pub(super) fn access(request: bool) -> &'static str {
    // SCScreenshotManager was introduced in macOS 14.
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

pub(super) fn capture(pid: i32) -> Option<Vec<u8>> {
    let (send, receive) = mpsc::sync_channel(1);
    let completion = RcBlock::new(move |content: *mut SCShareableContent, _: *mut NSError| {
        let capture = autoreleasepool(|_| unsafe {
            let content = content.as_ref()?;
            let windows = content.windows();
            let mut matches = windows.iter().filter(|window| {
                window.windowLayer() == 0
                    && window.isOnScreen()
                    && window
                        .owningApplication()
                        .is_some_and(|app| app.processID() == pid)
            });
            let window = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            let frame = window.frame();
            let (width, height) = (frame.size.width, frame.size.height);
            if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
                return None;
            }
            let scale = (640. / width.max(height)).min(1.);
            let filter = SCContentFilter::initWithDesktopIndependentWindow(
                SCContentFilter::alloc(),
                &window,
            );
            let config = SCStreamConfiguration::new();
            config.setWidth((width * scale).round().max(1.) as usize);
            config.setHeight((height * scale).round().max(1.) as usize);
            config.setShowsCursor(false);
            config.setIgnoreShadowsSingleWindow(true);
            Some((filter, config))
        });
        let Some((filter, config)) = capture else {
            let _ = send.try_send(None);
            return;
        };
        let send = send.clone();
        let frame = RcBlock::new(move |image: *mut CGImage, _: *mut NSError| {
            let bytes = autoreleasepool(|_| unsafe {
                let bitmap =
                    NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image.as_ref()?);
                let jpeg = bitmap.representationUsingType_properties(
                    NSBitmapImageFileType::JPEG,
                    &NSDictionary::new(),
                )?;
                Some(jpeg.to_vec())
            });
            let _ = send.try_send(bytes);
        });
        unsafe {
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &filter,
                &config,
                Some(&frame),
            );
        }
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &completion,
        );
    }
    receive
        .recv_timeout(Duration::from_millis(900))
        .ok()
        .flatten()
}
