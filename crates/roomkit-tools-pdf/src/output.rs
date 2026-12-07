//! What a call returns beside the pages' text.

use std::fmt::Write;

use roomkit_tools_core::append_facts;
use sealwax_core::Document;

use crate::{PdfInfo, PdfReadResult, PdfTextSource};

/// Bytes kept of each value of the document information.
const MAX_INFO_BYTES: usize = 1024;

pub(crate) fn info(document: &Document) -> PdfInfo {
    let mut entries = document.metadata().info;
    let mut take = |name| {
        let mut value = entries.remove(name)?;
        value.truncate(value.floor_char_boundary(MAX_INFO_BYTES));
        (!value.trim().is_empty()).then_some(value)
    };
    PdfInfo {
        title: take("Title"),
        author: take("Author"),
        subject: take("Subject"),
        keywords: take("Keywords"),
        creator: take("Creator"),
        producer: take("Producer"),
        created: take("CreationDate"),
        modified: take("ModDate"),
    }
}

/// The pages under their numbers, then a line of facts.
pub(crate) fn rendered(result: &PdfReadResult) -> String {
    let mut text = String::new();
    for page in &result.pages {
        let source = match page.source {
            PdfTextSource::Document => "",
            PdfTextSource::Ocr => ", ocr",
            PdfTextSource::None => ", no text",
        };
        // Writing to a string does not fail.
        let _ = writeln!(text, "[page {}{source}]", page.number);
        text.push_str(&page.text);
        text.push_str(if page.text.is_empty() { "\n" } else { "\n\n" });
    }
    // Quoted: the document's words cannot pass for a line of facts.
    let quoted = |value: &Option<String>| value.as_ref().map(|value| format!("{value:?}"));
    let info = &result.info;
    append_facts(
        &mut text,
        [
            ("page_count", Some(result.page_count.to_string())),
            ("title", quoted(&info.title)),
            ("author", quoted(&info.author)),
            ("subject", quoted(&info.subject)),
            ("keywords", quoted(&info.keywords)),
            ("creator", quoted(&info.creator)),
            ("producer", quoted(&info.producer)),
            ("created", quoted(&info.created)),
            ("modified", quoted(&info.modified)),
            (
                "next_offset",
                result.next_offset.map(|next| next.to_string()),
            ),
            ("revision", Some(result.revision.clone())),
        ],
    );
    text
}
