//! What is specific to Baidu's Unlimited-OCR: how it is asked, and the format
//! it answers in. Another model needs its own module, not another transport.
//!
//! It writes one block after another, each a label, a box on a 0..=999 grid
//! over the whole image, and the text read there:
//!
//! ```text
//! <|det|>title [24, 104, 198, 193]<|/det|>Shipping report
//! <|det|>image [46, 123, 938, 885]<|/det|>
//! ```

use std::collections::HashMap;

use roomkit_tools_core::ToolError;
use roomkit_tools_ocr::{OcrBlock, OcrPoint};

/// The instruction the model was trained on, right after the image.
pub(crate) const PROMPT: &str = "document parsing.";

const OPEN: &str = "<|det|>";
const CLOSE: &str = "<|/det|>";
/// The largest coordinate, the image's right or bottom edge.
const GRID: u16 = 999;
/// What the model writes for a region it saw no text in.
const NO_TEXT: &str = "[Non-Text]";
/// The same text at the same place this many times is a generation loop.
const LOOP: usize = 3;

/// Generation options the model needs.
pub(crate) fn options() -> serde_json::Value {
    serde_json::json!({
        // Special tokens of its vocabulary, which the server removes from the
        // text otherwise: without the cells' tags, a table's numbers are
        // joined into other numbers.
        "preserved_tokens": [OPEN, CLOSE, "<tr>", "</tr>", "<td>", "</td>"],
        // The closest the server has to the reference implementation's guard
        // (no 35-token sequence twice in 128 tokens). Its default breakers
        // include the newline, which ends every block, and the list cannot be
        // empty: a private-use character replaces them.
        "dry_multiplier": 0.8,
        "dry_base": 1.75,
        "dry_allowed_length": 35,
        "dry_penalty_last_n": 128,
        "dry_sequence_breakers": ["\u{e000}"],
    })
}

/// The text blocks of a complete transcription, in the model's order. Regions
/// without text, such as pictures, are left out.
///
/// # Errors
/// Text without a position and a transcription that repeats itself are
/// refused: the model invented at least part of either.
pub(crate) fn blocks(
    transcription: &str,
    width: u32,
    height: u32,
) -> Result<Vec<OcrBlock>, ToolError> {
    let transcription = transcription.trim();
    if transcription.is_empty() {
        return Ok(Vec::new());
    }
    // The model sometimes leaves out the first opening marker.
    let transcription = transcription.strip_prefix(OPEN).unwrap_or(transcription);
    let mut seen = HashMap::new();
    let mut blocks = Vec::new();
    for block in transcription.split(OPEN) {
        let (region, text) = block.split_once(CLOSE).ok_or_else(unpositioned)?;
        let region = position(region).ok_or_else(unpositioned)?;
        let text = text.trim();
        if text.is_empty() || text == NO_TEXT {
            continue;
        }
        let count = seen.entry((text, region)).or_insert(0_usize);
        *count += 1;
        if *count == LOOP {
            return Err(ToolError::UnsupportedResource(
                "the OCR model repeated itself: it cannot transcribe this image reliably".into(),
            ));
        }
        blocks.push(OcrBlock {
            text: text.to_owned(),
            score: None,
            polygon: polygon(region, width, height),
        });
    }
    Ok(blocks)
}

/// The box of `label [left, top, right, bottom]`.
fn position(region: &str) -> Option<[u16; 4]> {
    let (label, numbers) = region.trim().strip_suffix(']')?.split_once('[')?;
    let label = label.trim();
    if label.is_empty()
        || !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    let mut numbers = numbers.split(',').map(|n| n.trim().parse::<u16>().ok());
    let region = [
        numbers.next()??,
        numbers.next()??,
        numbers.next()??,
        numbers.next()??,
    ];
    (numbers.next().is_none() && region.iter().all(|n| *n <= GRID)).then_some(region)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "tool image dimensions are bounded; f32 is the contract's coordinate type"
)]
fn polygon([left, top, right, bottom]: [u16; 4], width: u32, height: u32) -> [OcrPoint; 4] {
    let scale = |value: u16, size: u32| f32::from(value) / f32::from(GRID) * size as f32;
    let (left, right) = (scale(left, width), scale(right, width));
    let (top, bottom) = (scale(top, height), scale(bottom, height));
    [(left, top), (right, top), (right, bottom), (left, bottom)].map(|(x, y)| OcrPoint { x, y })
}

fn unpositioned() -> ToolError {
    ToolError::UnsupportedResource(
        "the OCR model wrote text without a position: check that llama-server runs Unlimited-OCR"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(transcription: &str) -> Vec<String> {
        blocks(transcription, 1400, 400)
            .unwrap()
            .into_iter()
            .map(|block| block.text)
            .collect()
    }

    fn refusal(transcription: &str) -> String {
        match blocks(transcription, 1400, 400) {
            Err(ToolError::UnsupportedResource(message)) => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn blocks_keep_their_order_text_and_place_in_the_image() {
        let blocks = blocks(
            "<|det|>title [0, 0, 999, 999]<|/det|>Build agents for\nreal conversations.\n\
             <|det|>table [333, 0, 666, 999]<|/det|><table><tr><td>a</td></tr></table>",
            1400,
            400,
        )
        .unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "Build agents for\nreal conversations.");
        assert_eq!(blocks[1].text, "<table><tr><td>a</td></tr></table>");
        assert!(blocks.iter().all(|block| block.score.is_none()));
        let corners = |block: &OcrBlock| block.polygon.map(|point| (point.x, point.y));
        assert_eq!(
            corners(&blocks[0]),
            [(0.0, 0.0), (1400.0, 0.0), (1400.0, 400.0), (0.0, 400.0)]
        );
        assert!((blocks[1].polygon[0].x - 1400.0 / 3.0).abs() < 0.01);
    }

    #[test]
    fn the_first_opening_marker_is_optional_and_pictures_hold_no_text() {
        assert_eq!(
            texts(
                "header [47, 54, 314, 103]<|/det|>Request flow, version 2\n\
                 <|det|>image [46, 123, 938, 885]<|/det|>\n\
                 <|det|>text [19, 813, 50, 830]<|/det|>[Non-Text]"
            ),
            ["Request flow, version 2"]
        );
        assert_eq!(texts(" \n"), Vec::<String>::new());
    }

    #[test]
    fn text_without_a_valid_position_is_refused() {
        for transcription in [
            "The image contains no text.",
            "The image contains no text.\n<|det|>text [1, 2, 3, 4]<|/det|>a",
            "<|det|>text [1, 2, 3]<|/det|>a",
            "<|det|>text [1, 2, 3, 4, 5]<|/det|>a",
            "<|det|>text [1, 2, 3, 1000]<|/det|>a",
            "<|det|>text [1, 2, 3, -4]<|/det|>a",
            "<|det|>text [1, 2, 3, __import__('os')]<|/det|>a",
            "<|det|>[1, 2, 3, 4]<|/det|>a",
            "<|det|>text [1, 2, 3, 4]",
        ] {
            assert!(
                refusal(transcription).contains("without a position"),
                "{transcription}"
            );
        }
    }

    #[test]
    fn a_generation_loop_is_refused_but_repeated_words_are_not() {
        let line = "<|det|>title [229, 283, 303, 301]<|/det|>Voice setup\n";
        assert!(refusal(&line.repeat(3)).contains("repeated itself"));
        // The loop may alternate between blocks.
        let other = "<|det|>text [323, 282, 476, 301]<|/det|>Personality\n";
        assert!(refusal(&format!("{line}{other}").repeat(3)).contains("repeated itself"));
        // The same word on several rows is ordinary.
        let rows: Vec<_> = (0..20)
            .map(|row| format!("<|det|>text [10, {row}, 20, {row}]<|/det|>Yes"))
            .collect();
        assert_eq!(texts(&rows.join("\n")).len(), 20);
    }
}
