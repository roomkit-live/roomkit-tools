//! A page's words as plain text.

use sealwax_core::{Document, Result};
use sealwax_text::{TextLine, text_blocks};

/// The text a reader sees on a page, form values and notes included: a line
/// per row, a tab between the cells of a row, an empty line between blocks.
/// Empty when the page has none.
pub(crate) fn page(document: &Document, index: usize) -> Result<String> {
    let mut text = String::new();
    let mut previous: Option<TextLine> = None;
    for block in text_blocks(document, index, true)? {
        let mut first = true;
        for line in block.lines {
            if let Some(previous) = &previous {
                text.push_str(if continues_row(previous, &line) {
                    "\t"
                } else if first {
                    "\n\n"
                } else {
                    "\n"
                });
            }
            for (position, word) in line.words.iter().enumerate() {
                if position > 0 {
                    text.push(' ');
                }
                text.push_str(&word.text);
            }
            first = false;
            previous = Some(line);
        }
    }
    Ok(if text.trim().is_empty() {
        String::new()
    } else {
        text
    })
}

/// Whether `next` is drawn after `line` on the same row, as the next cell of a
/// table is: level with it and further along the writing direction. Only lines
/// that follow each other are compared, which keeps columns of prose apart.
fn continues_row(line: &TextLine, next: &TextLine) -> bool {
    let [x, y] = line.direction;
    if (x - next.direction[0]).abs() > 1e-3 || (y - next.direction[1]).abs() > 1e-3 {
        return false;
    }
    let (low, high) = extent(line, [-y, x]);
    let (next_low, next_high) = extent(next, [-y, x]);
    let level = high.min(next_high) - low.max(next_low);
    level > 0.5 * (high - low).min(next_high - next_low)
        && extent(next, [x, y]).0 >= extent(line, [x, y]).1 - 1.0
}

/// The interval a line's box covers along an axis.
fn extent(line: &TextLine, [x, y]: [f64; 2]) -> (f64, f64) {
    let [left, bottom, right, top] = line.bbox;
    (
        (left * x).min(right * x) + (bottom * y).min(top * y),
        (left * x).max(right * x) + (bottom * y).max(top * y),
    )
}
