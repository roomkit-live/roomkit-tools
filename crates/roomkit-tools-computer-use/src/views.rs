//! Visual identifiers live only for one locally selected image.
use image::{ImageFormat, ImageReader, RgbImage};
use roomkit_tools_core::ToolError;
use serde_json::{Value, json};
use std::{collections::HashMap, fmt, io::Cursor};

enum Target {
    Dock(String),
    Label([u32; 4]),
}

/// Local desktop target index. Only the label list returned by publish goes to the model.
#[derive(Default)]
pub struct DesktopViews {
    sequence: u64,
    pixels: Option<RgbImage>,
    targets: HashMap<String, Target>,
    published: bool,
}
impl fmt::Debug for DesktopViews {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopViews")
            .field("sequence", &self.sequence)
            .finish_non_exhaustive()
    }
}
fn stale() -> ToolError {
    ToolError::UnsupportedResource("Mouse target unavailable. Refresh the display.".into())
}
fn decode(jpeg: &[u8], size: (u32, u32)) -> Result<RgbImage, ToolError> {
    let dims = ImageReader::with_format(Cursor::new(jpeg), ImageFormat::Jpeg)
        .into_dimensions()
        .map_err(|_| stale())?;
    if size != dims
        || dims.0 > 8192
        || dims.1 > 8192
        || u64::from(dims.0) * u64::from(dims.1) > 16_777_216
    {
        return Err(stale());
    }
    image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg)
        .map(image::DynamicImage::into_rgb8)
        .map_err(|_| stale())
}
fn matches(before: &RgbImage, after: &RgbImage, [x, y, w, h]: [u32; 4]) -> bool {
    let mut diff = [0_u64; 3];
    // Per-channel RMS <= 4 tolerates JPEG rounding. Reject moved or changed text.
    let threshold = 16 * u64::from(w) * u64::from(h);
    for row in y..y + h {
        for col in x..x + w {
            let old = before.get_pixel(col, row);
            let new = after.get_pixel(col, row);
            for (i, total) in diff.iter_mut().enumerate() {
                *total += u64::from(old[i].abs_diff(new[i])).pow(2);
                if *total > threshold {
                    return false;
                }
            }
        }
    }
    true
}
impl DesktopViews {
    /// Start an empty local index.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// Return the current generation.
    #[must_use]
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    /// Revoke all targets and pending analysis. Return the next generation.
    pub fn clear(&mut self) -> u64 {
        self.sequence += 1;
        self.pixels = None;
        self.targets.clear();
        self.published = false;
        self.sequence
    }
    /// Decode one JPEG for local analysis and retain the exact reference pixels.
    /// # Errors
    /// Invalid geometry, a late frame or a duplicate preparation.
    pub fn prepare(
        &mut self,
        sequence: u64,
        jpeg: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, ToolError> {
        if self.sequence != sequence || self.pixels.is_some() {
            return Err(stale());
        }
        let pixels = decode(jpeg, (width, height))?;
        let data = pixels.as_raw().clone();
        self.pixels = Some(pixels);
        Ok(data)
    }
    /// Associate visible Dock items and OCR blocks with the prepared frame once.
    /// # Errors
    /// Analysis for a superseded or missing frame.
    pub fn publish(
        &mut self,
        sequence: u64,
        dock: &[Value],
        blocks: &[Value],
    ) -> Result<String, ToolError> {
        let size = self.pixels.as_ref().ok_or_else(stale)?.dimensions();
        if self.sequence != sequence || self.published {
            return Err(stale());
        }
        self.published = true;
        let mut labels = Vec::new();
        for item in dock.iter().take(24) {
            let (Some(app), Some(id)) = (item["application"].as_str(), item["target_id"].as_str())
            else {
                continue;
            };
            let key = format!("{}.{}", sequence, labels.len() + 1);
            labels.push(format!("[{key}] Dock {}", json!(app)));
            self.targets.insert(key, Target::Dock(id.to_owned()));
        }
        for block in blocks {
            if labels.len() >= 56 {
                break;
            }
            let Some(text) = block["text"].as_str() else {
                continue;
            };
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let Ok(rect @ [x, y, w, h]) = serde_json::from_value::<[u32; 4]>(block["rect"].clone())
            else {
                continue;
            };
            if !(2..=72).contains(&text.chars().count())
                || w == 0
                || h == 0
                || w > size.0.saturating_sub(x)
                || h > size.1.saturating_sub(y)
            {
                continue;
            }
            let key = format!("{}.{}", sequence, labels.len() + 1);
            labels.push(format!("[{key}] {}", json!(text)));
            self.targets.insert(key, Target::Label(rect));
        }
        Ok(labels.join("\n"))
    }
    /// Check a reference against current Dock identities or display pixels.
    /// The result is local input to the native driver's hit test.
    /// # Errors
    /// The reference expired or the display region changed.
    pub fn resolve(&self, key: &str, jpeg: &[u8], dock: &[Value]) -> Result<Value, ToolError> {
        match self.targets.get(key).ok_or_else(stale)? {
            Target::Dock(id) => dock
                .iter()
                .find(|v| v["target_id"].as_str() == Some(id))
                .cloned()
                .ok_or_else(stale),
            Target::Label(rect) => {
                let pixels = self.pixels.as_ref().ok_or_else(stale)?;
                let current = decode(jpeg, pixels.dimensions())?;
                if !matches(pixels, &current, *rect) {
                    return Err(stale());
                }
                let [x, y, w, h] = *rect;
                Ok(json!({"pixel":[x+w/2,y+h/2,pixels.width(),pixels.height()]}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
    fn frame(color: u8) -> Result<Vec<u8>, image::ImageError> {
        let mut data = vec![];
        JpegEncoder::new(&mut data).encode(
            &[color; 32 * 32 * 3],
            32,
            32,
            ExtendedColorType::Rgb8,
        )?;
        Ok(data)
    }
    #[test]
    fn stale_regions_and_late_results_never_target_the_new_view()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut views = DesktopViews::new();
        let seq = views.clear();
        let jpeg = frame(255)?;
        assert_eq!(views.prepare(seq, &jpeg, 32, 32)?.len(), 32 * 32 * 3);
        let dock = [json!({"target_id":"private","application":"Finder"})];
        let blocks = [
            json!({"text":"RBC","rect":[2,4,10,12]}),
            json!({"text":"bad","rect":[u32::MAX,0,7,9]}),
        ];
        assert_eq!(
            views.publish(seq, &dock, &blocks)?,
            "[1.1] Dock \"Finder\"\n[1.2] \"RBC\""
        );
        assert_eq!(
            views.resolve("1.2", &jpeg, &[])?["pixel"],
            json!([7, 10, 32, 32])
        );
        assert!(views.resolve("1.1", &jpeg, &[]).is_err());
        assert!(views.resolve("1.2", &frame(0)?, &[]).is_err());
        views.clear();
        assert!(views.publish(seq, &dock, &blocks).is_err());
        assert!(views.resolve("1.1", &jpeg, &dock).is_err());
        Ok(())
    }
}
