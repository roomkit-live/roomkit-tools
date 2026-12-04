//! A coordinate reference for pointing at controls missing from the accessibility tree.
use super::{MAX_IMAGE, capture::PixelSize};
use image::{ImageEncoder, Rgb, RgbImage, codecs::png::PngEncoder};
use roomkit_tools_core::ToolError;

const INK: Rgb<u8> = Rgb([16, 46, 66]);
const GUIDE: Rgb<u8> = Rgb([0, 115, 176]);
const WHITE: Rgb<u8> = Rgb([255; 3]);
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

fn label(canvas: &mut RgbImage, x: u32, y: u32, value: u32) {
    for (i, digit) in (0u32..).zip(
        value
            .to_string()
            .bytes()
            .filter_map(|b| DIGITS.get(usize::from(b - b'0'))),
    ) {
        let left = x + i * 8;
        for (row, bits) in (0u32..).zip(digit) {
            for col in 0..3 {
                if bits & (4 >> col) != 0 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            canvas.put_pixel(left + col * 2 + dx, y + row * 2 + dy, WHITE);
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn render(bytes: &[u8], size: &PixelSize) -> Result<Vec<u8>, ToolError> {
    let (w, h) = (size.width, size.height);
    if w.max(h) > 8192 || u64::from(w) * u64::from(h) > 8_000_000 {
        return Err(ToolError::LimitExceeded(
            "This window is too large for a coordinate grid. Inspect with coordinate_grid=false."
                .into(),
        ));
    }
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|_| {
            ToolError::UnsupportedResource("Could not decode the PNG for a coordinate grid.".into())
        })?
        .into_rgb8();
    // Enlarge small controls and their glyphs. Every ruler label stays in native pixels.
    let scale = if w.max(h) <= 640 { 2 } else { 1 };
    let (right, bottom) = (w * scale, h * scale);
    let mut canvas = RgbImage::from_pixel(right + 46, bottom + 20, INK);
    let image = if scale == 2 {
        image::imageops::resize(&image, right, bottom, image::imageops::FilterType::Nearest)
    } else {
        image
    };
    image::imageops::replace(&mut canvas, &image, 0, 0);
    let step = [25, 50, 100, 200, 500, 1000]
        .into_iter()
        .find(|s| *s * scale >= 40 && w.max(h).div_ceil(*s) <= 20)
        .unwrap_or(1000);
    for x in (0..w).step_by(step as usize) {
        let px = x * scale;
        for y in (0..bottom).step_by(6) {
            canvas.put_pixel(px, y, GUIDE);
            if y + 1 < bottom {
                canvas.put_pixel(px, y + 1, WHITE);
            }
        }
        label(&mut canvas, px, bottom + 5, x);
    }
    for y in (0..h).step_by(step as usize) {
        let py = y * scale;
        for x in (0..right).step_by(6) {
            canvas.put_pixel(x, py, GUIDE);
            if x + 1 < right {
                canvas.put_pixel(x + 1, py, WHITE);
            }
        }
        label(&mut canvas, right + 4, py, y);
    }
    let mut encoded = Vec::new();
    PngEncoder::new(&mut encoded)
        .write_image(
            canvas.as_raw(),
            canvas.width(),
            canvas.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|_| {
            ToolError::UnsupportedResource("Could not encode the coordinate grid.".into())
        })?;
    if encoded.len() > MAX_IMAGE {
        return Err(ToolError::LimitExceeded(
            "Coordinate grid exceeds 4 MiB. Inspect with coordinate_grid=false.".into(),
        ));
    }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rulers_are_outside_the_clickable_area_and_use_native_coordinates() {
        let src = RgbImage::from_pixel(51, 30, Rgb([75, 90, 0]));
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(src.as_raw(), 51, 30, image::ExtendedColorType::Rgb8)
            .unwrap();
        let bytes = render(&png, &PixelSize::png(&png).unwrap()).unwrap();
        let output = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert_eq!(output.dimensions(), (148, 80));
        assert_eq!(output.get_pixel(30, 30), src.get_pixel(15, 15));
        assert_eq!(*output.get_pixel(50, 6), GUIDE);
        assert_eq!(*output.get_pixel(50, 65), WHITE);
        assert_eq!(*output.get_pixel(106, 50), WHITE);
    }

    #[test]
    fn huge_grids_are_rejected_before_decoding() {
        let err = render(
            &[],
            &PixelSize {
                width: 8192,
                height: 8192,
            },
        )
        .unwrap_err();
        assert!(matches!(err, ToolError::LimitExceeded(_)));
    }
}
