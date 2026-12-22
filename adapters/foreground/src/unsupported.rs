//! Systems without a backend. The host still builds and can say so.
use crate::{
    Access, AppId, Error, ForegroundBackend, Frame, FrameReader, Host, Labels, Ongoing, Point,
    Result, Travel, gestures::Gesture,
};

/// A desktop that cannot be read or controlled.
#[derive(Clone, Copy, Debug)]
pub struct NoForeground;

impl NoForeground {
    /// Never fails. The host is not used.
    ///
    /// # Errors
    /// None on this system.
    pub fn new(_: Host) -> std::io::Result<Self> {
        Ok(Self)
    }
}

impl FrameReader for NoForeground {
    fn capture(&mut self, _: AppId) -> Result<Frame> {
        Err(Error::Unsupported)
    }
}

impl Travel for NoForeground {
    fn advance(&mut self) -> Result<bool> {
        Err(Error::Unsupported)
    }
}

impl ForegroundBackend for NoForeground {
    fn driver(&self) -> &'static str {
        "none"
    }
    fn access(&self) -> Access {
        Access {
            failure: Some(Error::Unsupported),
            ..Access::default()
        }
    }
    fn foreground(&self) -> Option<AppId> {
        None
    }
    fn restore(&self, _: Option<AppId>) {}
    fn tab_held(&self) -> bool {
        false
    }
    fn reduced_motion(&self) -> bool {
        true
    }
    fn reader(&self) -> Box<dyn FrameReader> {
        Box::new(*self)
    }
    fn labels_at(&self, _: Point) -> Labels {
        Labels::known(Vec::new())
    }
    fn focused_labels(&self) -> Labels {
        Labels::known(Vec::new())
    }
    fn travel(&self, _: Point) -> Box<dyn Travel> {
        Box::new(*self)
    }
    fn begin(
        &self,
        _: &Gesture,
        _: AppId,
        _: &dyn Fn() -> bool,
    ) -> Result<Option<Box<dyn Ongoing>>> {
        Err(Error::Unsupported)
    }
}
