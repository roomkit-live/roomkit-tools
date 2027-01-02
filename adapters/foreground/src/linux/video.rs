//! One PipeWire reader per active request. The portal owns the consent,
//! including when there is no reader.
use super::{PortalForeground, cause::Cause, portal::Portal};
use crate::{AppId, Error, Frame, FrameReader, Result, Surfaces};
use image::RgbImage;
use pipewire as pw;
use pw::{
    loop_::Timeout,
    properties::properties,
    spa::{
        param::{
            ParamType,
            format::{FormatProperties as Field, MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{self, Pod},
        utils::{Direction, SpaTypes},
    },
    stream::{StreamFlags, StreamListener, StreamRc, StreamState},
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const FAILED: Error = Error::Capture;

/// Opens its stream at the first frame. The PipeWire callbacks and their event
/// loop stay on the thread that asks for it.
pub(super) struct Frames {
    desktop: PortalForeground,
    reader: Option<Reader>,
}

impl Frames {
    pub fn new(desktop: PortalForeground) -> Self {
        Self {
            desktop,
            reader: None,
        }
    }
}

impl FrameReader for Frames {
    fn capture(&mut self, app: AppId) -> Result<Frame> {
        let shared = &self.desktop.shared;
        let host = &shared.host;
        let portal = shared
            .portal()
            .map_err(|error| host.failed("video", "no sharing session", error))?;
        let reader = match &mut self.reader {
            Some(reader) => reader,
            none => none.insert(Reader::open(portal.clone())?),
        };
        if !Arc::ptr_eq(&reader.portal, &portal) {
            return Err(host.failed("video", "the sharing session changed", FAILED));
        }
        let pixels = reader.next()?;
        Ok(Frame {
            keyboard_owner: Some(app),
            display: None,
            pixels,
            // The portal exposes composited pixels, never window identities.
            // Keep the whole-display and local pixel checks.
            surfaces: Surfaces::Composited {
                own: shared.own_surfaces(&portal.monitor),
            },
            windows: Vec::new(),
            background: Vec::new(),
            panels: Vec::new(),
        })
    }
}

// Drop the listener before its stream and loop. All of them stay on the
// reader's thread, including the callbacks fired by iterate().
struct Reader {
    _listener: StreamListener<VideoInfoRaw>,
    stream: StreamRc,
    main: pw::main_loop::MainLoopRc,
    latest: Rc<RefCell<Option<RgbImage>>>,
    portal: Arc<Portal>,
}

impl Reader {
    fn open(portal: Arc<Portal>) -> Result<Self> {
        pw::init();
        let host = portal.host.clone();
        let fd = portal.open_video().map_err(|_| FAILED)?;
        let main = pw::main_loop::MainLoopRc::new(None)
            .map_err(host.logged("video · main loop", FAILED))?;
        let context = pw::context::ContextRc::new(&main, None)
            .map_err(host.logged("video · context", FAILED))?;
        let core = context
            .connect_fd_rc(fd, None)
            .map_err(host.logged("video · connection", FAILED))?;
        let stream = StreamRc::new(
            core,
            host.name,
            properties! {
                *pw::keys::MEDIA_TYPE => "Video",
                *pw::keys::MEDIA_CATEGORY => "Capture"
            },
        )
        .map_err(host.logged("video · stream", FAILED))?;
        let latest = Rc::new(RefCell::new(None));
        let destination = latest.clone();
        let size = portal.monitor.size;
        let source = portal.clone();
        let listener = stream
            .add_local_listener::<VideoInfoRaw>()
            .param_changed(|_, info, id, param| {
                if id == ParamType::Format.as_raw() {
                    *info = VideoInfoRaw::default();
                    if let Some(format) = param {
                        let _ = info.parse(format);
                    }
                }
            })
            .process(move |stream, info| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(data) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let chunk = data.chunk();
                if chunk.size() == 0 {
                    return;
                }
                let start = chunk.offset() as usize;
                let end = start + chunk.size() as usize;
                let stride = chunk.stride();
                let raw = info.size();
                if !source.pointer.bind((raw.width, raw.height)) {
                    *destination.borrow_mut() = None;
                    return;
                }
                *destination.borrow_mut() = data
                    .data()
                    .and_then(|bytes| bytes.get(start..end))
                    .and_then(|bytes| rgb(bytes, stride, info, size));
            })
            .register()
            .map_err(host.logged("video · listener", FAILED))?;
        let format = formats();
        let format = format
            .as_deref()
            .and_then(Pod::from_bytes)
            .ok_or_else(|| host.failed("video", "invalid format description", FAILED))?;
        stream
            .connect(
                Direction::Input,
                Some(portal.monitor.node),
                StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
                &mut [format],
            )
            .map_err(host.logged("video · connect", FAILED))?;
        Ok(Self {
            _listener: listener,
            stream,
            main,
            latest,
            portal,
        })
    }

    fn next(&self) -> Result<RgbImage> {
        let failed = |cause| self.portal.host.failed("video", cause, FAILED);
        let start = Instant::now();
        let mut ready = self.latest.borrow().is_some();
        loop {
            let timeout = if ready {
                Timeout::None
            } else {
                Timeout::Finite(Duration::from_millis(20))
            };
            let events = self.main.loop_().iterate(timeout);
            let state = self.stream.state();
            if events < 0 || matches!(state, StreamState::Error(_) | StreamState::Unconnected) {
                let cause = format_args!("events={events}, {}", state.cause());
                return Err(failed(cause));
            }
            // Compositors only publish changes. Drain pending buffers before
            // reusing pixels from a quiet, still-streaming monitor.
            if state == StreamState::Streaming && self.latest.borrow().is_some() {
                if ready && (events == 0 || start.elapsed() > Duration::from_millis(30)) {
                    return self.latest.borrow().clone().ok_or(FAILED);
                }
                ready = true;
            } else {
                ready = false;
            }
            if start.elapsed() > Duration::from_secs(3) {
                let cause = format_args!("no image for 3 s, {}", state.cause());
                return Err(failed(cause));
            }
        }
    }
}

fn formats() -> Option<Vec<u8>> {
    let raw = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(Field::MediaType, Id, MediaType::Video),
        pod::property!(Field::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(
            Field::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
    );
    Some(
        pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &pod::Value::Object(raw),
        )
        .ok()?
        .0
        .into_inner(),
    )
}

// The planner and accessibility hit tests share logical monitor coordinates.
// Only the pointer mapping converts them back to stream coordinates.
fn rgb(
    data: &[u8],
    stride: i32,
    info: &VideoInfoRaw,
    (width, height): (u32, u32),
) -> Option<RgbImage> {
    let size = info.size();
    let stride = usize::try_from(stride).ok()?;
    if size.width == 0
        || size.height == 0
        || size.width > 16384
        || size.height > 16384
        || stride < size.width as usize * 4
        || data.len() < stride.checked_mul(size.height as usize)?
    {
        return None;
    }
    let red = match info.format() {
        VideoFormat::BGRx | VideoFormat::BGRA => 2,
        VideoFormat::RGBx | VideoFormat::RGBA => 0,
        _ => return None,
    };
    let mut image = RgbImage::new(width, height);
    for (y, row) in image
        .as_mut()
        .chunks_exact_mut(width as usize * 3)
        .enumerate()
    {
        let offset = y * size.height as usize / height as usize * stride;
        for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let i = offset + (x * size.width as usize / width as usize) * 4;
            px.copy_from_slice(&[data[i + red], data[i + 1], data[i + 2 - red]]);
        }
    }
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pw::spa::utils::Rectangle;

    #[test]
    fn hidpi_sampling_respects_padding_and_rejects_short_rows() {
        let mut info = VideoInfoRaw::default();
        info.set_format(VideoFormat::BGRx);
        info.set_size(Rectangle {
            width: 4,
            height: 4,
        });
        let mut bytes = vec![0; 80];
        bytes[48..52].copy_from_slice(&[12, 23, 34, 0]);
        let image = rgb(&bytes, 20, &info, (2, 2)).unwrap();
        assert_eq!(image.get_pixel(1, 1).0, [34, 23, 12]);
        assert!(rgb(&bytes, 15, &info, (2, 2)).is_none());
        assert!(rgb(&bytes[..79], 20, &info, (2, 2)).is_none());
        assert!(rgb(&bytes, -20, &info, (2, 2)).is_none());
    }
}
