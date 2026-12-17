//! Load `ScreenCaptureKit` only on explicit pixel requests. Earlier macOS
//! versions must still be able to load the Python extension and list windows.
use super::{CancellationToken, Result, Target, Window, check, stale, started};
use crate::MAX_IMAGE;
use block2::RcBlock;
use objc2::{
    msg_send,
    rc::{Allocated, Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject},
};
use objc2_core_foundation::{CFMutableData, CFRetained, CFString, CFType, CGRect};
use objc2_core_graphics::{CGImage, CGPreflightScreenCaptureAccess};
use objc2_foundation::{NSArray, NSError};
use roomkit_tools_core::ToolError;
use std::{
    ffi::CStr,
    panic::AssertUnwindSafe,
    ptr::NonNull,
    sync::{
        OnceLock,
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    time::Duration,
};

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageDestinationCreateWithData(
        data: &CFMutableData,
        kind: &CFString,
        count: usize,
        options: *const CFType,
    ) -> *mut CFType;
    fn CGImageDestinationAddImage(destination: &CFType, image: &CGImage, properties: *const CFType);
    fn CGImageDestinationFinalize(destination: &CFType) -> bool;
}

fn unavailable() -> ToolError {
    ToolError::UnsupportedResource(
        "Could not capture the selected window with ScreenCaptureKit.".into(),
    )
}

fn encode(image: &CGImage) -> Result<Vec<u8>> {
    let data = CFMutableData::new(None, 0).ok_or_else(unavailable)?;
    // SAFETY: one live image, a private mutable buffer and the public PNG
    // type identifier. Create transfers ownership. Finalize precedes all reads.
    unsafe {
        let dest = CGImageDestinationCreateWithData(
            &data,
            &CFString::from_str("public.png"),
            1,
            std::ptr::null(),
        );
        let dest = CFRetained::from_raw(NonNull::new(dest).ok_or_else(unavailable)?);
        CGImageDestinationAddImage(&dest, image, std::ptr::null());
        if !CGImageDestinationFinalize(&dest) {
            return Err(unavailable());
        }
    }
    if usize::try_from(data.length()).map_err(|_| unavailable())? > MAX_IMAGE {
        return Err(ToolError::LimitExceeded(
            "Window screenshot exceeds 4 MiB.".into(),
        ));
    }
    Ok(data.to_vec())
}

fn class(name: &CStr) -> Result<&'static AnyClass> {
    AnyClass::get(name).ok_or_else(unavailable)
}

fn attempt<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    objc2::exception::catch(AssertUnwindSafe(|| autoreleasepool(|_| f())))
        .map_err(|_| unavailable())?
}

// The filter reports the scale of the selected window, independently of the main display.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "finite positive pixels up to 8192"
)]
fn pixels(points: f64, scale: f32) -> Result<usize> {
    let count = (points * f64::from(scale)).round();
    if !(1.0..=8192.0).contains(&count) {
        return Err(ToolError::LimitExceeded(
            "Invalid or oversized window capture.".into(),
        ));
    }
    Ok(count as usize)
}

fn capture(
    content: &AnyObject,
    target: Target,
    cancel: CancellationToken,
    done: SyncSender<Result<Vec<u8>>>,
) -> Result<()> {
    check(&cancel)?;
    let filter = class(c"SCContentFilter")?;
    let config = class(c"SCStreamConfiguration")?;
    let manager = class(c"SCScreenshotManager")?;
    // SAFETY: the SCShareableContent completion supplies this object and
    // owns it throughout the callback. Select the exact SCWindow and PID.
    let (filter, config) = unsafe {
        let windows: Retained<NSArray<AnyObject>> = msg_send![content, windows];
        let window = windows
            .iter()
            .find(|w| {
                let number: u32 = msg_send![&**w, windowID];
                number == target.number
            })
            .ok_or_else(stale)?;
        let app: Option<Retained<AnyObject>> = msg_send![&window, owningApplication];
        let pid: i32 = msg_send![&app.ok_or_else(stale)?, processID];
        if pid != target.pid || started(pid) != Some(target.started) {
            return Err(stale());
        }
        let alloc: Allocated<AnyObject> = msg_send![filter, alloc];
        let filter: Retained<AnyObject> =
            msg_send![alloc, initWithDesktopIndependentWindow: &*window];
        let rect: CGRect = msg_send![&filter, contentRect];
        let scale: f32 = msg_send![&filter, pointPixelScale];
        let w = pixels(rect.size.width, scale)?;
        let h = pixels(rect.size.height, scale)?;
        if w * h > 16_000_000 {
            return Err(ToolError::LimitExceeded(
                "Window exceeds 16 megapixels.".into(),
            ));
        }
        let config: Retained<AnyObject> = msg_send![config, new];
        let _: () = msg_send![&config, setWidth:w];
        let _: () = msg_send![&config, setHeight:h];
        let _: () = msg_send![&config, setShowsCursor:false];
        let _: () = msg_send![&config, setIgnoreShadowsSingleWindow:true];
        (filter, config)
    };
    check(&cancel)?;
    let handler = RcBlock::new(move |image: *const CGImage, error: *mut NSError| {
        let result = attempt(|| {
            check(&cancel)?;
            if !error.is_null() {
                return Err(unavailable());
            }
            // SAFETY: the completion owns its nullable CGImage until return.
            encode(unsafe { image.as_ref() }.ok_or_else(unavailable)?)
        });
        drop(done.try_send(result));
    });
    // SAFETY: macOS 14+ selector, retained SCContentFilter, configuration,
    // and a copied block capturing only thread-safe owned Rust values.
    unsafe {
        let _: () = msg_send![manager, captureImageWithFilter: &*filter, configuration: &*config, completionHandler: &*handler];
    }
    Ok(())
}

pub(super) fn png(window: &Window, cancel: &CancellationToken) -> Result<Vec<u8>> {
    static LOADED: OnceLock<bool> = OnceLock::new();
    if !objc2::available!(macos = 14.0)
        || !LOADED.get_or_init(|| {
            // SAFETY: fixed system path. Keep the framework loaded for the life
            // of the process, including completions arriving after cancellation.
            unsafe {
                !libc::dlopen(
                    c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit"
                        .as_ptr(),
                    libc::RTLD_LAZY,
                )
                .is_null()
            }
        })
    {
        return Err(ToolError::UnsupportedResource(
            "Native capture requires macOS 14 or later.".into(),
        ));
    }
    if !CGPreflightScreenCaptureAccess() {
        return Err(ToolError::AccessRefused("Grant Screen Recording to the host application in System Settings > Privacy & Security.".into()));
    }
    let target = window.target;
    let token = cancel.clone();
    let (done, reply) = mpsc::sync_channel(1);
    attempt(|| {
        let source = class(c"SCShareableContent")?;
        let handler = RcBlock::new(move |content: *mut AnyObject, error: *mut NSError| {
            if let Err(e) = attempt(|| {
                if !error.is_null() {
                    return Err(unavailable());
                }
                // SAFETY: shareable content is valid for this completion.
                let content = unsafe { content.as_ref() }.ok_or_else(unavailable)?;
                capture(content, target, token.clone(), done.clone())
            }) {
                drop(done.try_send(Err(e)));
            }
        });
        // SAFETY: the callback owns all state, and only onscreen windows
        // are requested. No display filter or screen-wide fallback exists.
        unsafe {
            let _: () = msg_send![source, getShareableContentExcludingDesktopWindows: true, onScreenWindowsOnly: true, completionHandler: &*handler];
        }
        Ok(())
    })?;
    loop {
        check(cancel)?;
        match reply.recv_timeout(Duration::from_millis(25)) {
            Ok(data) => return data,
            Err(RecvTimeoutError::Timeout) => (),
            Err(RecvTimeoutError::Disconnected) => return Err(unavailable()),
        }
    }
}
