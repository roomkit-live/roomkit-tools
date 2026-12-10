//! macOS cameras through `AVFoundation`: their list, and one photo.
//!
//! With `win32`, the desktop crate's only unsafe code: `AVFoundation` has no
//! safe interface. Each unsafe block calls `AVFoundation` with arguments made
//! just before it, and says why the call is sound. A call that may raise an
//! Objective-C exception runs inside `objc2::exception::catch`, which turns
//! the exception into an error instead of letting it unwind through Rust.
//! Every function here blocks; the desktop runs them on a blocking thread.
//!
//! The photo is a frame of the camera's video, kept once the camera has run
//! long enough for its exposure: the frames come on a dispatch queue of this
//! module's own, so nothing waits for the application's main thread, which a
//! library cannot count on running.
#![expect(unsafe_code, reason = "AVFoundation has no safe interface")]

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use image::RgbImage;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
#[expect(deprecated, reason = "AVCaptureDeviceTypeExternal needs macOS 14")]
use objc2_av_foundation::AVCaptureDeviceTypeExternalUnknown;
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession,
    AVCaptureDeviceInput, AVCaptureDevicePosition, AVCaptureDeviceTypeBuiltInWideAngleCamera,
    AVCaptureOutput, AVCaptureSession, AVCaptureSessionPresetHigh, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetDataSize, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetWidth, CVPixelBufferIsPlanar, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_32BGRA, kCVReturnSuccess,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString,
};
use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

use crate::CameraInfo;

/// A camera runs at least this long after its first frame before one is
/// kept, since the first frames of most cameras are dark...
const SETTLE_AT_LEAST: Duration = Duration::from_secs(1);
/// ...and at most this long, for a camera that keeps adjusting.
const SETTLE_AT_MOST: Duration = Duration::from_millis(2500);
/// How often a wait looks at the cancellation token and the deadline.
const TICK: Duration = Duration::from_millis(50);
/// The dispatch queue the frames come on.
const FRAME_QUEUE: &str = "roomkit-tools.camera";

const CAMERA_PERMISSION: &str = "macOS does not let this application use the camera. Allow it in System Settings > Privacy & Security > Camera, for the application that started this one (the terminal, for a program run in one), then try again.";

/// What the frame delegate hands over, once.
type Delivered = Result<RgbImage, ToolError>;

/// The cameras, by `AVFoundation`'s identifiers; the system's default camera
/// is marked. Listing turns no camera on and asks no permission.
pub(crate) fn cameras() -> Result<Vec<CameraInfo>, ToolError> {
    autoreleasepool(|_| {
        let video = video()?;
        // SAFETY: AVMediaTypeVideo is a media type this call accepts; it
        // returns the default video device or none.
        let default = unsafe { AVCaptureDevice::defaultDeviceWithMediaType(video) }
            // SAFETY: reads a device's identifier.
            .map(|device| unsafe { device.uniqueID() }.to_string());
        let found = devices(video)?;
        Ok(usable(&found)
            .map(|device| {
                // SAFETY: reads a device's identifier and name.
                let (id, name) = unsafe { (device.uniqueID(), device.localizedName()) };
                let id = id.to_string();
                CameraInfo {
                    name: name.to_string(),
                    default: default.as_deref() == Some(id.as_str()),
                    id,
                }
            })
            .collect())
    })
}

/// A photo from the camera whose identifier is `id`, asking the person for
/// the camera first when they have not answered yet.
pub(crate) fn photo(
    id: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<RgbImage, ToolError> {
    autoreleasepool(|_| {
        let video = video()?;
        authorize(video, deadline, cancel)?;
        let found = devices(video)?;
        let device = usable(&found)
            // SAFETY: reads a device's identifier.
            .find(|device| unsafe { device.uniqueID() }.to_string() == id)
            .ok_or_else(|| {
                ToolError::UnsupportedResource(
                    "The camera is no longer connected; camera_list lists the cameras.".into(),
                )
            })?;
        // SAFETY: a new capture session, not yet configured.
        let session = unsafe { AVCaptureSession::new() };
        // SAFETY: a new video output, not yet in a session.
        let output = unsafe { AVCaptureVideoDataOutput::new() };
        // SAFETY: an input for a connected video device, or the error that
        // says why it cannot open.
        let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
            .map_err(|error| refused("open the camera", &error))?;
        let (sender, delivered) = mpsc::sync_channel(1);
        let delegate = FrameDelegate::new(sender);
        let queue = DispatchQueue::new(FRAME_QUEUE, None);
        let settings = bgra_settings();
        let configured = objc2::exception::catch(AssertUnwindSafe(|| {
            // SAFETY: configures a session that is not running, between
            // beginConfiguration and commitConfiguration, with an input and
            // an output it accepts; the preset is AVFoundation's constant.
            // The output hands its frames to the delegate on a serial queue;
            // the delegate's state is atomic or behind a mutex, and both
            // outlive the session's run.
            unsafe {
                output.setVideoSettings(Some(&settings));
                output.setSampleBufferDelegate_queue(
                    Some(ProtocolObject::from_ref(&*delegate)),
                    Some(&queue),
                );
                session.beginConfiguration();
                let preset = AVCaptureSessionPresetHigh;
                if session.canSetSessionPreset(preset) {
                    session.setSessionPreset(preset);
                }
                let fits = session.canAddInput(&input) && session.canAddOutput(&output);
                if fits {
                    session.addInput(&input);
                    session.addOutput(&output);
                }
                session.commitConfiguration();
                fits
            }
        }));
        if !matches!(configured, Ok(true)) {
            return Err(ToolError::UnsupportedResource(
                "AVFoundation cannot take a photo with this camera.".into(),
            ));
        }
        let running = Running::start(&session)?;
        settle(&device, delegate.ivars(), deadline, cancel)?;
        delegate.ivars().take.store(true, Ordering::Release);
        let photo = wait(&delivered, deadline, cancel)?;
        drop(running);
        photo
    })
}

/// `AVMediaTypeVideo`, which macOS always defines.
fn video() -> Result<&'static NSString, ToolError> {
    // SAFETY: reads an immutable constant of AVFoundation.
    unsafe { AVMediaTypeVideo }.ok_or_else(|| {
        ToolError::UnsupportedResource("AVFoundation defines no video media type.".into())
    })
}

/// The built-in, Continuity and external cameras, in `AVFoundation`'s order.
fn devices(video: &NSString) -> Result<Retained<NSArray<AVCaptureDevice>>, ToolError> {
    // SAFETY: reads two device-type constants of AVFoundation, both defined
    // since macOS 10.15. AVCaptureDeviceTypeExternal, the newer name of the
    // second, needs macOS 14: a build naming it would not load on macOS 13.
    #[expect(deprecated, reason = "AVCaptureDeviceTypeExternal needs macOS 14")]
    let types = unsafe {
        NSArray::from_slice(&[
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVCaptureDeviceTypeExternalUnknown,
        ])
    };
    objc2::exception::catch(AssertUnwindSafe(|| {
        // SAFETY: valid device types and media type; an unspecified position
        // finds the cameras wherever they face.
        let found = unsafe {
            AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
                &types,
                Some(video),
                AVCaptureDevicePosition::Unspecified,
            )
        };
        // SAFETY: reads the session's list.
        unsafe { found.devices() }
    }))
    .map_err(|_| ToolError::UnsupportedResource("AVFoundation could not list the cameras.".into()))
}

/// The connected cameras that are not suspended (a closed laptop's).
fn usable(
    devices: &NSArray<AVCaptureDevice>,
) -> impl Iterator<Item = Retained<AVCaptureDevice>> + '_ {
    devices
        .iter()
        // SAFETY: reads two state properties of a device.
        .filter(|device| unsafe { device.isConnected() && !device.isSuspended() })
}

/// Return when the person allows the camera, asking them if they have not
/// answered yet and waiting for their answer until the deadline.
fn authorize(
    video: &NSString,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    // SAFETY: AVMediaTypeVideo is a media type this call accepts.
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) };
    if status == AVAuthorizationStatus::Authorized {
        return Ok(());
    }
    if status != AVAuthorizationStatus::NotDetermined {
        return Err(ToolError::AccessRefused(CAMERA_PERMISSION.into()));
    }
    let (sender, answer) = mpsc::sync_channel(1);
    let handler = RcBlock::new(move |granted: Bool| {
        // The waiting side may be gone: nobody is told then.
        let _ = sender.try_send(granted.as_bool());
    });
    // SAFETY: AVMediaTypeVideo is a media type this call accepts; the block
    // owns its sender and may run on any queue.
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &handler) };
    match wait(&answer, deadline, cancel) {
        Ok(true) => Ok(()),
        Ok(false) => Err(ToolError::AccessRefused(CAMERA_PERMISSION.into())),
        Err(ToolError::LimitExceeded(_)) => Err(ToolError::LimitExceeded(
            "macOS is asking the person to allow the camera; once they have, take the photo again."
                .into(),
        )),
        Err(error) => Err(error),
    }
}

/// A running session, stopped on drop.
struct Running<'a>(&'a AVCaptureSession);

impl<'a> Running<'a> {
    fn start(session: &'a AVCaptureSession) -> Result<Self, ToolError> {
        // SAFETY: starts a configured session on this blocking thread, as
        // AVFoundation asks (startRunning blocks until the camera runs).
        let started = objc2::exception::catch(AssertUnwindSafe(|| unsafe {
            session.startRunning();
            session.isRunning()
        }));
        let running = Self(session);
        if matches!(started, Ok(true)) {
            Ok(running)
        } else {
            Err(ToolError::UnsupportedResource(
                "The camera did not start; another application may be using it.".into(),
            ))
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        // SAFETY: stops a session this guard started; stopping a session that
        // already stopped does nothing.
        unsafe { self.0.stopRunning() };
    }
}

/// Wait for the camera's first frame, then let its exposure and white
/// balance settle.
fn settle(
    device: &AVCaptureDevice,
    frames: &Frames,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    while !frames.seen.load(Ordering::Acquire) {
        stop_if_asked(deadline, cancel)?;
        std::thread::sleep(TICK);
    }
    let first = Instant::now();
    loop {
        stop_if_asked(deadline, cancel)?;
        let ran = first.elapsed();
        // SAFETY: reads two state properties of a device.
        let adjusting = unsafe { device.isAdjustingExposure() || device.isAdjustingWhiteBalance() };
        if ran >= SETTLE_AT_MOST || (ran >= SETTLE_AT_LEAST && !adjusting) {
            return Ok(());
        }
        std::thread::sleep(TICK);
    }
}

/// Video settings that ask for 32-bit BGRA frames, which every camera's
/// frames are converted to.
fn bgra_settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: reads an immutable constant of CoreVideo.
    let key: &NSString = unsafe { kCVPixelBufferPixelFormatTypeKey }.as_ref();
    let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
    let value: &AnyObject = &format;
    NSDictionary::from_slices(&[key], &[value])
}

/// The frame of a sample buffer the output delivered, as RGB pixels.
fn pixels(buffer: &CMSampleBuffer) -> Delivered {
    let unreadable = || {
        ToolError::UnsupportedResource("The camera delivered a frame in an unknown format.".into())
    };
    // SAFETY: reads the image of a sample buffer AVFoundation delivered; the
    // image is retained while it is read.
    let image = unsafe { buffer.image_buffer() }.ok_or_else(unreadable)?;
    if CVPixelBufferGetPixelFormatType(&image) != kCVPixelFormatType_32BGRA
        || CVPixelBufferIsPlanar(&image)
    {
        return Err(unreadable());
    }
    let read_only = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: locks a pixel buffer for reading, as its base address needs.
    if unsafe { CVPixelBufferLockBaseAddress(&image, read_only) } != kCVReturnSuccess {
        return Err(unreadable());
    }
    let pixels = bgra_to_rgb(&image).ok_or_else(unreadable);
    // SAFETY: releases the lock taken above, with the same flags.
    unsafe { CVPixelBufferUnlockBaseAddress(&image, read_only) };
    pixels
}

/// The pixels of a locked, non-planar BGRA pixel buffer, without alpha.
fn bgra_to_rgb(image: &CVPixelBuffer) -> Option<RgbImage> {
    let (width, height) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image));
    let stride = CVPixelBufferGetBytesPerRow(image);
    let base = CVPixelBufferGetBaseAddress(image).cast::<u8>().cast_const();
    let row = width.checked_mul(4)?;
    let span = stride
        .checked_mul(height.checked_sub(1)?)?
        .checked_add(row)?;
    if base.is_null() || width == 0 || stride < row || CVPixelBufferGetDataSize(image) < span {
        return None;
    }
    // SAFETY: the buffer is locked, and from its base address holds `height`
    // rows `stride` bytes apart, the last one `row` bytes long at least.
    let bytes = unsafe { std::slice::from_raw_parts(base, span) };
    let mut rgb = Vec::with_capacity(width.checked_mul(height)?.checked_mul(3)?);
    for y in 0..height {
        let start = y * stride;
        let (pixels, _) = bytes.get(start..start + row)?.as_chunks::<4>();
        for &[blue, green, red, _] in pixels {
            rgb.extend_from_slice(&[red, green, blue]);
        }
    }
    RgbImage::from_raw(u32::try_from(width).ok()?, u32::try_from(height).ok()?, rgb)
}

/// The first value sent on `answer`, unless the token is cancelled or the
/// deadline passes first.
fn wait<T>(
    answer: &Receiver<T>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<T, ToolError> {
    loop {
        stop_if_asked(deadline, cancel)?;
        let left = deadline.saturating_duration_since(Instant::now());
        match answer.recv_timeout(TICK.min(left)) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(ToolError::UnsupportedResource(
                    "AVFoundation dropped the request without an answer.".into(),
                ));
            }
        }
    }
}

fn stop_if_asked(deadline: Instant, cancel: &CancellationToken) -> Result<(), ToolError> {
    if cancel.is_cancelled() {
        Err(ToolError::Cancelled)
    } else if Instant::now() >= deadline {
        Err(ToolError::LimitExceeded(
            "the camera did not deliver a photo before the deadline".into(),
        ))
    } else {
        Ok(())
    }
}

/// `AVFoundation`'s refusal, in the system's words.
fn refused(operation: &str, error: &NSError) -> ToolError {
    let reason = error.localizedDescription();
    ToolError::UnsupportedResource(format!("macOS could not {operation}: {reason}"))
}

/// What the frame delegate shares with the waiting side.
struct Frames {
    /// Set by the first frame.
    seen: AtomicBool,
    /// Set by the waiting side once the camera settled: the next frame is
    /// the photo.
    take: AtomicBool,
    /// Where the photo goes, taken by the frame that is the photo.
    sender: Mutex<Option<SyncSender<Delivered>>>,
}

define_class!(
    // SAFETY:
    // - NSObject has no subclassing requirements.
    // - FrameDelegate does not implement Drop.
    // - Its state is atomic or behind a mutex: AVFoundation calls it on the
    //   frame queue.
    #[unsafe(super(NSObject))]
    #[name = "RoomKitToolsFrameDelegate"]
    #[ivars = Frames]
    struct FrameDelegate;

    unsafe impl NSObjectProtocol for FrameDelegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for FrameDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn frame(
            &self,
            _output: &AVCaptureOutput,
            buffer: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let frames = self.ivars();
            frames.seen.store(true, Ordering::Release);
            if !frames.take.load(Ordering::Acquire) {
                return;
            }
            let sender = frames
                .sender
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(sender) = sender {
                // The waiting side may be gone, after the deadline.
                drop(sender.try_send(pixels(buffer)));
            }
        }
    }
);

impl FrameDelegate {
    fn new(sender: SyncSender<Delivered>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Frames {
            seen: AtomicBool::new(false),
            take: AtomicBool::new(false),
            sender: Mutex::new(Some(sender)),
        });
        // SAFETY: NSObject's init on a fresh allocation of this class.
        unsafe { msg_send![super(this), init] }
    }
}
