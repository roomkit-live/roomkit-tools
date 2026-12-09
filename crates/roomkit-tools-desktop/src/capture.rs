//! Prepare a captured PNG for a model: bounded edge, bounded bytes, no metadata.

use std::io::Cursor;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::{ImageEncoder, ImageFormat, ImageReader, Limits, RgbImage};
use roomkit_tools_core::ToolError;
use roomkit_tools_image::{ImageMime, ImagePayload};

use crate::DesktopLimits;

/// Largest captured file read, before decoding: a 6K display as PNG fits.
pub(crate) const MAX_CAPTURE_BYTES: usize = 128 * 1024 * 1024;
/// Decoder allocation bound: 8K by 8K RGBA.
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
/// A capture is never made smaller than this edge to fit the byte budget.
const MIN_EDGE: u32 = 64;

#[derive(Debug)]
pub(crate) struct Prepared {
    pub original_width: u32,
    pub original_height: u32,
    pub width: u32,
    pub height: u32,
    pub resized: bool,
    pub image: ImagePayload,
}

pub(crate) fn prepare(png: &[u8], limits: &DesktopLimits) -> Result<Prepared, ToolError> {
    let mut reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    let mut bounds = Limits::default();
    bounds.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(bounds);
    let decoded = reader.decode().map_err(|error| match error {
        image::ImageError::Limits(_) => {
            ToolError::LimitExceeded("the capture is too large to decode".into())
        }
        image::ImageError::Decoding(_)
        | image::ImageError::Encoding(_)
        | image::ImageError::Parameter(_)
        | image::ImageError::Unsupported(_)
        | image::ImageError::IoError(_) => {
            ToolError::UnsupportedResource("the desktop returned an invalid capture".into())
        }
    })?;
    // Transparent window corners become black: a model reads no alpha.
    let pixels = decoded.to_rgb8();
    drop(decoded);
    let (original_width, original_height) = pixels.dimensions();
    let mut edge = u32::try_from(limits.max_edge).unwrap_or(u32::MAX);
    loop {
        let (width, height) = fit(original_width, original_height, edge);
        let resized = (width, height) != (original_width, original_height);
        let encoded = if resized {
            encode(&image::imageops::resize(
                &pixels,
                width,
                height,
                FilterType::Triangle,
            ))?
        } else {
            encode(&pixels)?
        };
        if encoded.len() <= limits.max_image_bytes {
            return Ok(Prepared {
                original_width,
                original_height,
                width,
                height,
                resized,
                image: ImagePayload {
                    mime_type: ImageMime::Png,
                    base64: STANDARD.encode(encoded),
                },
            });
        }
        let next = width.max(height).saturating_mul(3) / 4;
        if next < MIN_EDGE {
            return Err(ToolError::LimitExceeded(
                "the capture does not fit the image byte limit at any size".into(),
            ));
        }
        edge = next;
    }
}

/// The size within `edge`, keeping the aspect ratio; never larger than the source.
fn fit(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= edge || longest == 0 {
        return (width, height);
    }
    let scale = |side: u32| {
        let scaled = u64::from(side) * u64::from(edge) / u64::from(longest);
        u32::try_from(scaled).unwrap_or(edge).max(1)
    };
    (scale(width), scale(height))
}

fn encode(pixels: &RgbImage) -> Result<Vec<u8>, ToolError> {
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, PngFilter::Adaptive)
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|_| ToolError::UnsupportedResource("the capture could not be encoded".into()))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let pixels = RgbImage::from_fn(width, height, |x, y| {
            let byte = |value: u32| u8::try_from(value % 256).unwrap();
            image::Rgb([byte(x), byte(y), byte(x * y)])
        });
        encode(&pixels).unwrap()
    }

    #[test]
    fn fit_keeps_the_ratio_and_never_upscales() {
        assert_eq!(fit(2880, 1800, 1568), (1568, 980));
        assert_eq!(fit(800, 600, 1568), (800, 600));
        assert_eq!(fit(1, 10_000, 100), (1, 100));
    }

    #[test]
    fn a_large_capture_is_resized_to_the_edge() {
        let limits = DesktopLimits {
            max_edge: 100,
            ..DesktopLimits::default()
        };
        let prepared = prepare(&png(400, 200), &limits).unwrap();
        assert_eq!(
            (prepared.original_width, prepared.original_height),
            (400, 200)
        );
        assert_eq!((prepared.width, prepared.height), (100, 50));
        assert!(prepared.resized);
        assert_eq!(prepared.image.mime_type, ImageMime::Png);
    }

    #[test]
    fn the_byte_budget_shrinks_the_capture_or_fails() {
        let source = png(512, 512);
        let fitting = DesktopLimits {
            max_image_bytes: source.len() / 3,
            ..DesktopLimits::default()
        };
        let prepared = prepare(&source, &fitting).unwrap();
        assert!(prepared.resized && prepared.width < 512);
        let impossible = DesktopLimits {
            max_image_bytes: 10,
            ..DesktopLimits::default()
        };
        assert!(matches!(
            prepare(&source, &impossible),
            Err(ToolError::LimitExceeded(_))
        ));
    }

    #[test]
    fn invalid_bytes_are_refused() {
        assert!(matches!(
            prepare(b"not a png", &DesktopLimits::default()),
            Err(ToolError::UnsupportedResource(_))
        ));
    }
}
