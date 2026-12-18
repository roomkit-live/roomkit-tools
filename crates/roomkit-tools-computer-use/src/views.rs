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
    // A duplicate is ambiguous even when it falls past the prompt's label budget.
    labels: HashMap<String, Option<String>>,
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
        self.labels.clear();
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
            let Some(text) = block["text"].as_str() else {
                continue;
            };
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let Ok(rect @ [x, y, w, h]) = serde_json::from_value::<[u32; 4]>(block["rect"].clone())
            else {
                continue;
            };
            if !(1..=72).contains(&text.chars().count())
                || w == 0
                || h == 0
                || w > size.0.saturating_sub(x)
                || h > size.1.saturating_sub(y)
            {
                continue;
            }
            let normalized = text.to_lowercase();
            if let Some(key) = self.labels.get_mut(&normalized) {
                *key = None;
            } else if labels.len() < 56 {
                self.labels.insert(
                    normalized,
                    Some(format!("{}.{}", sequence, labels.len() + 1)),
                );
            }
            if labels.len() >= 56 {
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

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    label: String,
    clicks: u8,
}

/// A short list of named follow-ups to one click. No coordinates or native
/// handles survive a step. The host supplies newly observed frames and hit tests.
pub struct ClickSequence {
    steps: std::collections::VecDeque<Step>,
    previous: u64,
    application: Option<String>,
    expected: Option<&'static str>,
    observed: Option<u64>,
}
impl fmt::Debug for ClickSequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClickSequence")
            .field("remaining", &self.remaining())
            .finish_non_exhaustive()
    }
}
impl ClickSequence {
    /// Validate the whole continuation before the host sends its initial click.
    /// Each step has exactly a label and a click count of one or two.
    /// # Errors
    /// Rejects empty, malformed or oversized plans. Repeated key labels are allowed on new frames.
    pub fn new(steps: Value, sequence: u64) -> Result<Self, ToolError> {
        let invalid = || ToolError::InvalidInput("Expected one to eight named clicks".into());
        if !steps
            .as_array()
            .is_some_and(|items| (1..=8).contains(&items.len()))
        {
            return Err(invalid());
        }
        let mut steps: std::collections::VecDeque<Step> =
            serde_json::from_value(steps).map_err(|_| invalid())?;
        for step in &mut steps {
            step.label = step
                .label
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            if !(1..=2).contains(&step.clicks) || !(1..=72).contains(&step.label.chars().count()) {
                return Err(invalid());
            }
        }
        Ok(Self {
            steps,
            previous: sequence,
            application: None,
            expected: None,
            observed: None,
        })
    }
    /// How many follow-ups have not yet been authorized.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.steps.len()
    }

    /// Ask each incoming view for the next exact label. None means keep watching.
    /// # Errors
    /// Stops on an ambiguous label, old view, partial gesture or application switch.
    pub fn candidate(
        &mut self,
        views: &DesktopViews,
        receipt: &Value,
    ) -> Result<Option<String>, ToolError> {
        let step = self.steps.front().ok_or_else(stale)?;
        self.observed = None;
        let app = receipt["application"]
            .as_str()
            .filter(|a| !a.is_empty())
            .ok_or_else(stale)?;
        let sent = receipt["sent"].as_str().ok_or_else(stale)?;
        if views.sequence <= self.previous
            || receipt.get("error").is_some()
            || !matches!(sent, "mouse_click" | "mouse_double_click")
            || self.expected.is_some_and(|expected| expected != sent)
            || self
                .application
                .as_deref()
                .is_some_and(|prior| prior != app)
        {
            return Err(stale());
        }
        self.application.get_or_insert_with(|| app.to_owned());
        self.observed = Some(views.sequence);
        match views.labels.get(&step.label) {
            Some(Some(key)) => Ok(Some(key.clone())),
            Some(None) => Err(ToolError::UnsupportedResource(
                "Ambiguous visible label".into(),
            )),
            None => Ok(None),
        }
    }

    /// Consume one step only after revalidating the reference and its hit application.
    /// Returns the number of clicks to send through the native driver.
    /// # Errors
    /// Rejects a stale reference, the wrong label or a different application.
    pub fn accept(
        &mut self,
        views: &DesktopViews,
        key: &str,
        application: &str,
    ) -> Result<u8, ToolError> {
        let step = self.steps.front().ok_or_else(stale)?;
        if views.labels.get(&step.label).and_then(Option::as_deref) != Some(key) {
            return Err(stale());
        }
        self.advance(views, application)
    }

    /// Accept a fresh exact native accessibility hit when OCR missed the label.
    /// The host must first resolve it through `NativeMouse::label_target`.
    /// # Errors
    /// Rejects conflicting OCR evidence, a different label, stale view or app.
    pub fn accept_accessible(
        &mut self,
        views: &DesktopViews,
        label: &str,
        application: &str,
    ) -> Result<u8, ToolError> {
        let step = self.steps.front().ok_or_else(stale)?;
        if views.labels.contains_key(&step.label)
            || label
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
                != step.label
        {
            return Err(stale());
        }
        self.advance(views, application)
    }

    fn advance(&mut self, views: &DesktopViews, application: &str) -> Result<u8, ToolError> {
        let step = self.steps.front().ok_or_else(stale)?;
        if self.application.as_deref() != Some(application)
            || self.observed != Some(views.sequence)
            || !views.published
            || views.sequence <= self.previous
        {
            return Err(stale());
        }
        self.previous = views.sequence;
        let clicks = step.clicks;
        self.expected = Some(if clicks == 2 {
            "mouse_double_click"
        } else {
            "mouse_click"
        });
        self.steps.pop_front();
        Ok(clicks)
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
    fn keypad_sequences_and_accessible_fallback_still_require_each_new_hit()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut views = DesktopViews::new();
        let jpeg = frame(255)?;
        let labels = ["1", "+", "6", "1", "="];
        let steps: Vec<_> = labels
            .iter()
            .map(|s| json!({"label":s,"clicks":1}))
            .collect();
        let mut plan = ClickSequence::new(json!(steps), views.sequence())?;
        let receipt = json!({"application":"Calculator","sent":"mouse_click"});
        for label in labels {
            let seq = views.clear();
            views.prepare(seq, &jpeg, 32, 32)?;
            if label == "+" {
                views.publish(seq, &[], &[])?;
                assert!(plan.accept_accessible(&views, label, "Calculator").is_err());
                assert!(plan.candidate(&views, &receipt)?.is_none());
                assert!(plan.accept_accessible(&views, label, "Other").is_err());
                assert!(plan.accept_accessible(&views, "-", "Calculator").is_err());
                assert_eq!(plan.accept_accessible(&views, label, "Calculator")?, 1);
            } else {
                views.publish(seq, &[], &[json!({"text":label,"rect":[2,3,6,8]})])?;
                let key = plan.candidate(&views, &receipt)?.ok_or("missing digit")?;
                assert!(plan.accept_accessible(&views, label, "Calculator").is_err());
                assert_eq!(plan.accept(&views, &key, "Calculator")?, 1);
            }
        }
        assert_eq!(plan.remaining(), 0);
        assert!(ClickSequence::new(json!(vec![json!({"label":"1","clicks":1}); 9]), 0).is_err());
        Ok(())
    }
    #[test]
    fn continuation_uses_only_new_unambiguous_same_app_hits()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut views = DesktopViews::new();
        let jpeg = frame(255)?;
        let mut plan = ClickSequence::new(
            json!([{"label":"RBC","clicks":2},{"label":"2025.pdf","clicks":2}]),
            views.sequence(),
        )?;
        let receipt = json!({"application":"Finder","sent":"mouse_click"});
        let rbc = json!({"text":"RBC","rect":[1,2,3,4]});
        assert!(plan.candidate(&views, &receipt).is_err());
        for labels in [vec![], vec![rbc.clone(), rbc.clone()], vec![rbc]] {
            let seq = views.clear();
            views.prepare(seq, &jpeg, 32, 32)?;
            views.publish(seq, &[], &labels)?;
            let candidate = plan.candidate(&views, &receipt);
            match labels.len() {
                0 => assert!(candidate?.is_none()),
                1 => {
                    let key = candidate?.ok_or("missing key")?;
                    assert!(plan.accept(&views, &key, "Other").is_err());
                    assert_eq!(plan.accept(&views, &key, "Finder")?, 2);
                    assert!(plan.candidate(&views, &receipt).is_err());
                }
                _ => assert!(candidate.is_err()),
            }
        }
        views.clear();
        assert!(plan.candidate(&views, &receipt).is_err());
        assert_eq!(plan.remaining(), 1);
        assert!(ClickSequence::new(json!([{"label":"RBC","clicks":1,"x":12}]), 0).is_err());
        Ok(())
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
