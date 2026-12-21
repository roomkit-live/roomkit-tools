//! Input uses pixels in the encoded window capture, including on scaled desktops.
use roomkit_tools_core::ToolError;
use serde_json::{Map, Value};

#[derive(PartialEq, Eq)]
pub(super) struct PixelSize {
    pub(super) width: u32,
    pub(super) height: u32,
}

impl PixelSize {
    fn new(width: u32, height: u32) -> Option<Self> {
        (width > 0 && height > 0).then_some(Self { width, height })
    }

    pub(super) fn png(bytes: &[u8]) -> Option<Self> {
        let header = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR")?;
        let (width, rest) = header.split_first_chunk::<4>()?;
        let height = rest.first_chunk::<4>()?;
        Self::new(u32::from_be_bytes(*width), u32::from_be_bytes(*height))
    }

    pub(super) fn reported(state: &Value) -> Option<Self> {
        Self::new(
            state["screenshot_width"].as_u64()?.try_into().ok()?,
            state["screenshot_height"].as_u64()?.try_into().ok()?,
        )
    }

    fn bounds(&self) -> String {
        format!(
            "{} x {} pixels (x=0..{}, y=0..{})",
            self.width,
            self.height,
            self.width - 1,
            self.height - 1
        )
    }

    pub(super) fn guidance(&self) -> String {
        format!(
            "The native window area is {}. The origin is the top left. Click or drag in these image coordinates. The driver converts them to desktop coordinates (screen_point).",
            self.bounds()
        )
    }

    pub(super) fn check_points(&self, args: &Map<String, Value>) -> Result<(), ToolError> {
        for (x_name, y_name) in [("x", "y"), ("from_x", "from_y"), ("to_x", "to_y")] {
            if let (Some(x), Some(y)) = (
                args.get(x_name).and_then(Value::as_u64),
                args.get(y_name).and_then(Value::as_u64),
            ) && (x >= u64::from(self.width) || y >= u64::from(self.height))
            {
                return Err(ToolError::InvalidInput(format!(
                    "Point ({x}, {y}) is outside the current screenshot of {}. Inspect the target again and use the target's center in the new image.",
                    self.bounds()
                )));
            }
        }
        Ok(())
    }
}
