//! Prepare a capture or a photo for a model: bounded edge, bounded bytes, no
//! metadata.

use std::io::Cursor;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Limits, RgbImage};
use roomkit_tools_core::ToolError;
use roomkit_tools_image::{ImageMime, ImagePayload};

use crate::DesktopLimits;

/// Largest captured file read, before decoding: a 6K display as PNG fits.
pub(crate) const MAX_CAPTURE_BYTES: usize = 128 * 1024 * 1024;
/// Decoder allocation bound: 8K by 8K RGBA.
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
/// An image is never made smaller than this edge to fit the byte budget.
const MIN_EDGE: u32 = 64;
/// Quality of a prepared photo.
const JPEG_QUALITY: u8 = 85;

/// What is prepared, and how it is encoded for the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    /// A screen capture, as PNG: lossless, for the text on screen.
    Png,
    /// A camera photo, as JPEG.
    Jpeg,
}

impl Encoding {
    fn noun(self) -> &'static str {
        match self {
            Self::Png => "capture",
            Self::Jpeg => "photo",
        }
    }

    fn mime(self) -> ImageMime {
        match self {
            Self::Png => ImageMime::Png,
            Self::Jpeg => ImageMime::Jpeg,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Prepared {
    pub original_width: u32,
    pub original_height: u32,
    pub width: u32,
    pub height: u32,
    pub resized: bool,
    pub image: ImagePayload,
}

/// Decode a PNG or JPEG `source`, turned upright as its metadata says, and
/// encode it again within the host's edge and byte limits, without metadata.
pub(crate) fn prepare(
    source: &[u8],
    encoding: Encoding,
    limits: &DesktopLimits,
) -> Result<Prepared, ToolError> {
    let noun = encoding.noun();
    let invalid =
        || ToolError::UnsupportedResource(format!("the desktop returned an invalid {noun}"));
    let decode_error = |error: image::ImageError| match error {
        image::ImageError::Limits(_) => {
            ToolError::LimitExceeded(format!("the {noun} is too large to decode"))
        }
        image::ImageError::Decoding(_)
        | image::ImageError::Encoding(_)
        | image::ImageError::Parameter(_)
        | image::ImageError::Unsupported(_)
        | image::ImageError::IoError(_) => invalid(),
    };
    let mut reader = ImageReader::new(Cursor::new(source))
        .with_guessed_format()
        .map_err(|_| invalid())?;
    let mut bounds = Limits::default();
    bounds.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(bounds);
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut upright = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    upright.apply_orientation(orientation);
    // Transparent window corners become black: a model reads no alpha.
    let pixels = upright.to_rgb8();
    drop(upright);
    prepare_pixels(&pixels, encoding, limits)
}

/// Encode `pixels` within the host's edge and byte limits.
pub(crate) fn prepare_pixels(
    pixels: &RgbImage,
    encoding: Encoding,
    limits: &DesktopLimits,
) -> Result<Prepared, ToolError> {
    let noun = encoding.noun();
    let (original_width, original_height) = pixels.dimensions();
    let mut edge = u32::try_from(limits.max_edge).unwrap_or(u32::MAX);
    loop {
        let (width, height) = fit(original_width, original_height, edge);
        let resized = (width, height) != (original_width, original_height);
        let encoded = if resized {
            encode(
                &image::imageops::resize(pixels, width, height, FilterType::Triangle),
                encoding,
            )?
        } else {
            encode(pixels, encoding)?
        };
        if encoded.len() <= limits.max_image_bytes {
            return Ok(Prepared {
                original_width,
                original_height,
                width,
                height,
                resized,
                image: ImagePayload {
                    mime_type: encoding.mime(),
                    base64: STANDARD.encode(encoded),
                },
            });
        }
        let next = width.max(height).saturating_mul(3) / 4;
        if next < MIN_EDGE {
            return Err(ToolError::LimitExceeded(format!(
                "the {noun} does not fit the image byte limit at any size"
            )));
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

fn encode(pixels: &RgbImage, encoding: Encoding) -> Result<Vec<u8>, ToolError> {
    let mut bytes = Vec::new();
    let (width, height) = pixels.dimensions();
    let written = match encoding {
        Encoding::Png => {
            PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, PngFilter::Adaptive)
                .write_image(
                    pixels.as_raw(),
                    width,
                    height,
                    image::ExtendedColorType::Rgb8,
                )
        }
        Encoding::Jpeg => JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY).write_image(
            pixels.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgb8,
        ),
    };
    written.map_err(|_| {
        ToolError::UnsupportedResource(format!("the {} could not be encoded", encoding.noun()))
    })?;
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
        encode(&pixels, Encoding::Png).unwrap()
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
        let prepared = prepare(&png(400, 200), Encoding::Png, &limits).unwrap();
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
        let prepared = prepare(&source, Encoding::Png, &fitting).unwrap();
        assert!(prepared.resized && prepared.width < 512);
        let impossible = DesktopLimits {
            max_image_bytes: 10,
            ..DesktopLimits::default()
        };
        assert!(matches!(
            prepare(&source, Encoding::Png, &impossible),
            Err(ToolError::LimitExceeded(_))
        ));
    }

    #[test]
    fn invalid_bytes_are_refused() {
        assert!(matches!(
            prepare(b"not a png", Encoding::Png, &DesktopLimits::default()),
            Err(ToolError::UnsupportedResource(_))
        ));
    }

    #[test]
    fn a_photo_is_prepared_as_jpeg() {
        let limits = DesktopLimits {
            max_edge: 120,
            ..DesktopLimits::default()
        };
        let mut source = Vec::new();
        let pixels = RgbImage::from_pixel(240, 160, image::Rgb([200, 120, 40]));
        JpegEncoder::new_with_quality(&mut source, 90)
            .write_image(pixels.as_raw(), 240, 160, image::ExtendedColorType::Rgb8)
            .unwrap();
        let prepared = prepare(&source, Encoding::Jpeg, &limits).unwrap();
        assert_eq!((prepared.width, prepared.height), (120, 80));
        assert_eq!(prepared.image.mime_type, ImageMime::Jpeg);
        let bytes = STANDARD.decode(&prepared.image.base64).unwrap();
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Jpeg
        );
    }
}
