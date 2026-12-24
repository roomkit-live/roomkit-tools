//! Convert one logical point for the portal session that supplied the frame.
use crate::Host;
use std::sync::Mutex;

type Size = (u32, u32);

pub(super) struct Mapping {
    host: Host,
    logical: Size,
    mutter: bool,
    stream: Mutex<Stream>,
}

enum Stream {
    Pending,
    Bound(Size),
    Changed,
}

#[derive(Debug, PartialEq)]
pub(super) struct Motion {
    pub absolute: (f64, f64),
    pub remaining: (f64, f64),
}

impl Mapping {
    pub fn new(host: Host, logical: Size, explicit_logical_size: bool) -> Self {
        Self {
            host,
            logical,
            mutter: super::gnome() && !explicit_logical_size,
            stream: Mutex::new(Stream::Pending),
        }
    }

    // A pending gesture must never acquire a new scale during pointer travel.
    pub fn bind(&self, size: Size) -> bool {
        if size.0 == 0 || size.1 == 0 {
            return false;
        }
        let Ok(mut stream) = self.stream.lock() else {
            return false;
        };
        match *stream {
            Stream::Pending => {
                self.host.trace(format_args!(
                    "pointer · logical={:?} stream={size:?} mutter={}",
                    self.logical, self.mutter
                ));
                *stream = Stream::Bound(size);
                true
            }
            Stream::Bound(previous) if previous == size => true,
            Stream::Bound(_) => {
                self.host.trace(format_args!(
                    "pointer · stream size changed, renew desktop access"
                ));
                *stream = Stream::Changed;
                false
            }
            Stream::Changed => false,
        }
    }

    /// How to reach a pixel, or a place between two of them.
    pub fn motion<T: Into<f64>>(&self, (x, y): (T, T)) -> Option<Motion> {
        let (x, y) = (x.into(), y.into());
        let (w, h) = self.logical;
        if x >= f64::from(w) || y >= f64::from(h) {
            return None;
        }
        let Stream::Bound((sw, sh)) = *self.stream.lock().ok()? else {
            return None;
        };
        let (ax, dx) = axis(x, w, if self.mutter { sw } else { w });
        let (ay, dy) = axis(y, h, if self.mutter { sh } else { h });
        Some(Motion {
            absolute: (ax, ay),
            remaining: (dx, dy),
        })
    }
}

// Mutter divides absolute stream coordinates by monitor scale, but the
// portal bounds each absolute axis by the advertised logical size. Anchor
// inside those bounds and complete any remaining distance in logical units.
fn axis(point: f64, logical: u32, stream: u32) -> (f64, f64) {
    let scale = f64::from(stream) / f64::from(logical);
    let target = point * scale;
    let anchor = target.min(f64::from(logical - 1));
    (anchor, (target - anchor) / scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(mutter: bool) -> Mapping {
        Mapping {
            host: Host::test(),
            logical: (1920, 1080),
            mutter,
            stream: Mutex::new(Stream::Pending),
        }
    }

    #[test]
    fn hidpi_dock_and_content_land_at_the_proposed_points() {
        let map = mapping(true);
        assert!(map.motion((33, 65)).is_none());
        assert!(map.bind((3840, 2160)));
        let dock = map.motion((33, 65)).unwrap();
        assert_eq!(dock.absolute, (66., 130.));
        assert_eq!(dock.remaining, (0., 0.));
        for (x, y) in [(0, 0), (1230, 792), (1919, 1079), (12, 1000)] {
            let Motion {
                absolute: (ax, ay),
                remaining: (dx, dy),
            } = map.motion((x, y)).unwrap();
            assert!(ax < 1920. && ay < 1080.);
            assert_eq!(ax / 2. + dx, f64::from(x));
            assert_eq!(ay / 2. + dy, f64::from(y));
        }
        assert!(map.motion((1920, 0)).is_none());
        assert!(map.motion((0, 1080)).is_none());
        assert!(map.bind((3840, 2160)));
        assert!(!map.bind((1920, 1080)));
        assert!(map.motion((33, 65)).is_none());
        assert!(!map.bind((3840, 2160)));
    }

    #[test]
    fn only_mutter_stream_coordinates_need_scaling() {
        for (mutter, size) in [(false, (3840, 2160)), (true, (1920, 1080))] {
            let map = mapping(mutter);
            assert!(map.bind(size));
            let motion = map.motion((1230, 792)).unwrap();
            assert_eq!(motion.absolute, (1230., 792.));
            assert_eq!(motion.remaining, (0., 0.));
        }
    }
}
