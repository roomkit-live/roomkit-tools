//! The cameras: their list and one photo, through `AVFoundation` on macOS,
//! `WinRT` on Windows, and the video devices with ffmpeg on Linux.

use std::path::Path;
use std::time::Instant;

use image::RgbImage;
use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

use crate::CameraInfo;
use crate::capture::MAX_CAPTURE_BYTES;
use crate::helper::{Capture, Helper, Ran};
use crate::local::blocking;
use crate::platform::Platform;

/// Cameras listed at most.
pub(crate) const MAX_CAMERAS: usize = 64;
/// Where Linux describes its video devices.
const VIDEO4LINUX: &str = "/sys/class/video4linux";
/// How long a camera runs before its photo, for its exposure to settle: the
/// first frames of most cameras are dark.
const WARM_UP: &str = "1";

/// A photo and the camera that took it.
#[derive(Debug)]
pub(crate) struct Photo {
    /// The camera's name.
    pub camera: String,
    pub picture: Picture,
}

/// A photo as the system gives it.
#[derive(Debug)]
pub(crate) enum Picture {
    /// A file, PNG or JPEG: `ffmpeg`'s or `WinRT`'s.
    Encoded(Vec<u8>),
    /// Pixels: a frame of `AVFoundation`'s video.
    Pixels(RgbImage),
}

/// The host's cameras, the default one first.
pub(crate) async fn list(
    platform: Platform,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Vec<CameraInfo>, ToolError> {
    let mut cameras = match platform {
        Platform::MacOs => mac_cameras().await?,
        Platform::Windows => windows_cameras().await?,
        Platform::X11 | Platform::Wayland | Platform::PortalWayland(_) | Platform::NoDisplay => {
            blocking(|| video_devices(Path::new(VIDEO4LINUX))).await?
        }
        Platform::Other(system) => return Err(not_here(system)),
    };
    if cancel.is_cancelled() {
        return Err(ToolError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(ToolError::LimitExceeded(
            "the desktop call did not finish before the deadline".into(),
        ));
    }
    // The default first, the others in the system's order.
    cameras.sort_by_key(|camera| !camera.default);
    cameras.truncate(MAX_CAMERAS);
    Ok(cameras)
}

/// Take a photo with the camera `requested` names, or the default one.
pub(crate) async fn photo(
    platform: Platform,
    requested: Option<&str>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Photo, ToolError> {
    let cameras = list(platform, deadline, cancel).await?;
    let camera = resolve(&cameras, requested)?.clone();
    let picture = match platform {
        Platform::MacOs => Picture::Pixels(mac_photo(&camera.id, deadline, cancel).await?),
        Platform::Windows => Picture::Encoded(windows_photo(&camera.id, deadline, cancel).await?),
        Platform::X11 | Platform::Wayland | Platform::PortalWayland(_) | Platform::NoDisplay => {
            Picture::Encoded(ffmpeg_photo(&camera.id, deadline, cancel).await?)
        }
        Platform::Other(system) => return Err(not_here(system)),
    };
    Ok(Photo {
        camera: camera.name,
        picture,
    })
}

fn not_here(system: &str) -> ToolError {
    ToolError::UnsupportedResource(format!("The cameras of {system} are not supported yet."))
}

/// The camera `requested` names, by id, by name, or by part of one name; the
/// default camera when none is named.
pub(crate) fn resolve<'a>(
    cameras: &'a [CameraInfo],
    requested: Option<&str>,
) -> Result<&'a CameraInfo, ToolError> {
    let Some(first) = cameras.first() else {
        return Err(ToolError::UnsupportedResource(
            "No camera is connected to this computer.".into(),
        ));
    };
    let Some(requested) = requested.map(str::trim) else {
        return Ok(cameras
            .iter()
            .find(|camera| camera.default)
            .unwrap_or(first));
    };
    if let Some(camera) = cameras.iter().find(|camera| camera.id == requested) {
        return Ok(camera);
    }
    let wanted = requested.to_lowercase();
    let matching = |exact: bool| -> Vec<&CameraInfo> {
        cameras
            .iter()
            .filter(|camera| {
                let name = camera.name.to_lowercase();
                if exact {
                    name == wanted
                } else {
                    name.contains(&wanted)
                }
            })
            .collect()
    };
    let mut found = matching(true);
    if found.is_empty() {
        found = matching(false);
    }
    match found.as_slice() {
        [camera] => Ok(camera),
        [] => {
            let names: Vec<&str> = cameras
                .iter()
                .take(8)
                .map(|camera| camera.name.as_str())
                .collect();
            Err(ToolError::InvalidInput(format!(
                "No camera is named \"{requested}\"; the cameras are: {}.",
                names.join(", ")
            )))
        }
        several => {
            let named: Vec<String> = several
                .iter()
                .take(8)
                .map(|camera| format!("{} (id {})", camera.name, camera.id))
                .collect();
            Err(ToolError::InvalidInput(format!(
                "\"{requested}\" names several cameras: {}. Give the id of the one to use.",
                named.join(", ")
            )))
        }
    }
}

/// Linux's video capture devices under `root` (`/sys/class/video4linux`), by
/// number. A camera may have more nodes, for its metadata, under the same name
/// with a higher index: only the first of each counts. The default is the one
/// of lowest number.
pub(crate) fn video_devices(root: &Path) -> Vec<CameraInfo> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<(u32, String)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let number: u32 = entry
                .file_name()
                .to_str()?
                .strip_prefix("video")?
                .parse()
                .ok()?;
            let folder = entry.path();
            let index = std::fs::read_to_string(folder.join("index")).ok();
            if index.is_some_and(|index| index.trim() != "0") {
                return None;
            }
            let name = std::fs::read_to_string(folder.join("name"))
                .ok()
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("video{number}"));
            Some((number, name))
        })
        .collect();
    found.sort_unstable();
    found
        .into_iter()
        .take(MAX_CAMERAS)
        .enumerate()
        .map(|(position, (number, name))| CameraInfo {
            name,
            id: format!("/dev/video{number}"),
            default: position == 0,
        })
        .collect()
}

/// One frame of the video device `device`, after the camera ran for a second,
/// as PNG.
async fn ffmpeg_photo(
    device: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, ToolError> {
    let folder = blocking(|| tempfile::Builder::new().prefix("roomkit-photo-").tempdir())
        .await?
        .map_err(|source| ToolError::Io {
            operation: "create a folder for the photo",
            source,
        })?;
    let file = folder.path().join("photo.png");
    let output = file.to_string_lossy().into_owned();
    let ran = Helper::new(
        "ffmpeg",
        [
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-f",
            "v4l2",
            "-i",
            device,
            "-ss",
            WARM_UP,
            "-frames:v",
            "1",
            "-update",
            "1",
            "-y",
            output.as_str(),
        ],
        Capture::Errors,
    )
    .run(deadline, cancel)
    .await?;
    ffmpeg_failed(device, &ran)?;
    blocking(move || {
        let read = read_bounded(&file);
        drop(folder);
        read
    })
    .await?
}

/// Say why ffmpeg took no photo: the device refused, busy, or another reason.
fn ffmpeg_failed(device: &str, ran: &Ran) -> Result<(), ToolError> {
    if ran.success() {
        return Ok(());
    }
    let reason = ran.reason();
    let lower = reason.to_lowercase();
    Err(if lower.contains("permission denied") {
        ToolError::AccessRefused(format!(
            "This user may not open the camera {device}: add it to the video group, or allow the camera in the system's privacy settings ({reason})."
        ))
    } else if lower.contains("device or resource busy") {
        ToolError::UnsupportedResource(format!(
            "The camera {device} is in use by another application; close it and try again."
        ))
    } else if reason.is_empty() {
        ToolError::UnsupportedResource(format!("ffmpeg took no photo with {device}."))
    } else {
        ToolError::UnsupportedResource(format!("ffmpeg took no photo with {device}: {reason}"))
    })
}

fn read_bounded(file: &Path) -> Result<Vec<u8>, ToolError> {
    let size = std::fs::metadata(file)
        .map_err(|source| ToolError::Io {
            operation: "read the photo",
            source,
        })?
        .len();
    if size > MAX_CAPTURE_BYTES as u64 {
        return Err(ToolError::LimitExceeded(
            "the photo file is too large".into(),
        ));
    }
    std::fs::read(file).map_err(|source| ToolError::Io {
        operation: "read the photo",
        source,
    })
}

#[cfg(target_os = "macos")]
async fn mac_cameras() -> Result<Vec<CameraInfo>, ToolError> {
    blocking(crate::avf::cameras).await?
}

#[cfg(target_os = "macos")]
async fn mac_photo(
    id: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<RgbImage, ToolError> {
    let (id, cancel) = (id.to_owned(), cancel.clone());
    blocking(move || crate::avf::photo(&id, deadline, &cancel)).await?
}

#[cfg(not(target_os = "macos"))]
#[expect(clippy::unused_async, reason = "AVFoundation is macOS only")]
async fn mac_cameras() -> Result<Vec<CameraInfo>, ToolError> {
    Err(other_build("macOS"))
}

#[cfg(not(target_os = "macos"))]
#[expect(clippy::unused_async, reason = "AVFoundation is macOS only")]
async fn mac_photo(
    _id: &str,
    _deadline: Instant,
    _cancel: &CancellationToken,
) -> Result<RgbImage, ToolError> {
    Err(other_build("macOS"))
}

#[cfg(windows)]
async fn windows_cameras() -> Result<Vec<CameraInfo>, ToolError> {
    blocking(crate::win32::cameras).await?
}

#[cfg(windows)]
async fn windows_photo(
    id: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, ToolError> {
    let (id, cancel) = (id.to_owned(), cancel.clone());
    blocking(move || crate::win32::camera_photo(&id, deadline, &cancel)).await?
}

#[cfg(not(windows))]
#[expect(clippy::unused_async, reason = "WinRT is Windows only")]
async fn windows_cameras() -> Result<Vec<CameraInfo>, ToolError> {
    Err(other_build("Windows"))
}

#[cfg(not(windows))]
#[expect(clippy::unused_async, reason = "WinRT is Windows only")]
async fn windows_photo(
    _id: &str,
    _deadline: Instant,
    _cancel: &CancellationToken,
) -> Result<Vec<u8>, ToolError> {
    Err(other_build("Windows"))
}

/// Refuse a system's cameras on a build for another one, where
/// `Platform::current` never finds it.
fn other_build(system: &str) -> ToolError {
    ToolError::UnsupportedResource(format!(
        "The cameras of {system} are driven only by a build for {system}."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(name: &str, id: &str, default: bool) -> CameraInfo {
        CameraInfo {
            name: name.into(),
            id: id.into(),
            default,
        }
    }

    #[test]
    fn a_camera_is_found_by_id_name_or_part_of_its_name() {
        let cameras = [
            camera("FaceTime HD Camera", "built-in", true),
            camera("Logitech BRIO", "usb-1", false),
            camera("Logitech BRIO", "usb-2", false),
        ];
        assert_eq!(resolve(&cameras, None).unwrap().id, "built-in");
        assert_eq!(resolve(&cameras, Some("usb-2")).unwrap().id, "usb-2");
        assert_eq!(resolve(&cameras, Some("facetime")).unwrap().id, "built-in");
        assert_eq!(
            resolve(&cameras, Some(" FaceTime HD Camera ")).unwrap().id,
            "built-in"
        );
        let Err(ToolError::InvalidInput(several)) = resolve(&cameras, Some("brio")) else {
            panic!("two cameras share the name");
        };
        assert!(
            several.contains("usb-1") && several.contains("usb-2"),
            "{several}"
        );
        let Err(ToolError::InvalidInput(unknown)) = resolve(&cameras, Some("Insta360")) else {
            panic!("no camera has that name");
        };
        assert!(unknown.contains("FaceTime HD Camera"), "{unknown}");
        assert!(matches!(
            resolve(&[], None),
            Err(ToolError::UnsupportedResource(_))
        ));
    }

    #[test]
    fn linux_lists_each_cameras_first_node_by_number() {
        let root = tempfile::tempdir().unwrap();
        let node = |name: &str, label: Option<&str>, index: Option<&str>| {
            let folder = root.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            if let Some(label) = label {
                std::fs::write(folder.join("name"), format!("{label}\n")).unwrap();
            }
            if let Some(index) = index {
                std::fs::write(folder.join("index"), format!("{index}\n")).unwrap();
            }
        };
        node("video10", Some("Logitech BRIO"), Some("0"));
        node("video2", Some("Integrated Camera: Integrated C"), Some("0"));
        node("video3", Some("Integrated Camera: Integrated C"), Some("1"));
        node("video11", None, None);
        node("media0", Some("not a video device"), Some("0"));
        let cameras = video_devices(root.path());
        assert_eq!(
            cameras,
            [
                camera("Integrated Camera: Integrated C", "/dev/video2", true),
                camera("Logitech BRIO", "/dev/video10", false),
                camera("video11", "/dev/video11", false),
            ]
        );
        assert_eq!(video_devices(&root.path().join("missing")), []);
    }

    #[test]
    fn ffmpeg_failures_say_what_to_do() {
        let ran = |stderr: &str| Ran {
            status: Some(failed_status()),
            stdout: Vec::new(),
            stdout_truncated: false,
            stderr: stderr.into(),
        };
        assert!(matches!(
            ffmpeg_failed("/dev/video0", &ran("/dev/video0: Permission denied")),
            Err(ToolError::AccessRefused(_))
        ));
        let Err(ToolError::UnsupportedResource(busy)) = ffmpeg_failed(
            "/dev/video0",
            &ran("[video4linux2,v4l2 @ 0x1] ioctl(VIDIOC_STREAMON): Device or resource busy"),
        ) else {
            panic!("a busy camera is reported");
        };
        assert!(busy.contains("in use"), "{busy}");
    }

    fn failed_status() -> std::process::ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(1 << 8)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(1)
        }
    }
}
