//! A page as the picture an OCR backend recognizes.

use roomkit_tools_image::{DecodedImage, ImageMime};
use sealwax_core::{Document, Error, Limits};
use sealwax_raster::RenderOptions;
use tokio_util::sync::CancellationToken;

use crate::PdfReadLimits;

/// Pixels per point: 200 per inch.
const SCALE: f64 = 200.0 / 72.0;
/// Longest side in pixels, as the `ocr` tool's default.
const MAX_SIDE: f64 = 8192.0;

/// The bounds of a document whose pages are rendered, which decodes their
/// images; extracting text does not.
pub(crate) fn bounds(text: Limits, limits: &PdfReadLimits) -> Limits {
    let mut bounds = text;
    bounds.max_render_pixels = limits.max_render_pixels as u64;
    bounds.max_image_pixels = limits.max_image_pixels as u64;
    bounds
}

/// A page as a reader shows it, at the resolution its size and the document's
/// bounds allow; `None` once cancelled.
pub(crate) fn render(
    document: &Document,
    index: usize,
    cancel: &CancellationToken,
) -> Result<Option<DecodedImage>, Error> {
    let max_pixels = document.limits().max_render_pixels;
    let scale = document.geometry().get(index).map_or(SCALE, |page| {
        let width = page.crop_box.width() * page.user_unit;
        let height = page.crop_box.height() * page.user_unit;
        fitting_scale(width, height, max_pixels)
    });
    let options = RenderOptions::new(scale);
    let raster = sealwax_raster::render(document, index, &options, &|| cancel.is_cancelled())
        .map_err(|error| match error {
            sealwax_raster::Error::Pdf(error) => error,
            sealwax_raster::Error::Annots(_) | sealwax_raster::Error::Unrenderable | _ => {
                Error::Unsupported {
                    what: "rendering this page",
                }
            }
        })?;
    Ok(raster.map(|raster| {
        let (pixels, _) = raster.pixels.as_chunks::<4>();
        DecodedImage {
            mime: ImageMime::Png,
            original_width: raster.width,
            original_height: raster.height,
            orientation_applied: false,
            width: raster.width,
            height: raster.height,
            pixels: pixels
                .iter()
                .flat_map(|[r, g, b, _]| [*r, *g, *b])
                .collect(),
        }
    }))
}

/// Pixels per point of a page of this size in points, so that whole pixels
/// stay within the bounds whichever way it is turned.
fn fitting_scale(width: f64, height: f64, max_pixels: u64) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bound far below 2^52, compared with a rounded area"
    )]
    let scale = SCALE
        .min((max_pixels as f64 / (width * height)).sqrt())
        .min(MAX_SIDE / width.max(height));
    let whole = |points: f64| (points * scale).floor().max(1.0) / points;
    if scale < SCALE {
        whole(width).min(whole(height))
    } else {
        scale
    }
}

/// Whether nothing is drawn: every pixel has the first one's colour.
pub(crate) fn blank(image: &DecodedImage) -> bool {
    let (pixels, _) = image.pixels.as_chunks::<3>();
    pixels.iter().all(|pixel| Some(pixel) == pixels.first())
}
