use std::fmt::Write as _;

use roomkit_tools_core::{Output, ToolError};

use crate::extract::{Control, Outlined, SourceOutline};
use crate::{
    CodeLanguage, CodeOutlineInput, CodeOutlineLimits, CodeOutlinePage, CodeSymbol, SymbolKind,
};

pub(crate) fn render(
    path: String,
    language: CodeLanguage,
    source: SourceOutline,
    input: &CodeOutlineInput,
    limits: CodeOutlineLimits,
    control: &Control,
) -> Result<Output<CodeOutlinePage>, ToolError> {
    let total = source.symbols.len();
    let offset = input.offset.get();
    if offset > total && !(offset == 1 && total == 0) {
        return Err(ToolError::InvalidInput(
            "offset is beyond the last symbol".into(),
        ));
    }
    let count = input
        .limit
        .map_or(limits.max_symbols, |n| n.get().min(limits.max_symbols));
    let label = match language {
        CodeLanguage::Rust => "Rust",
        CodeLanguage::Python => "Python",
        CodeLanguage::Typescript => "TypeScript",
        CodeLanguage::Tsx => "TSX",
    };
    let mut output = Output::new(
        CodeOutlinePage {
            path,
            language,
            revision: source.revision,
            symbols: Vec::new(),
            total_symbols: total,
            syntax_errors: source.syntax_errors,
            truncated: false,
            next_offset: None,
        },
        if source.syntax_errors {
            format!("{label} outline; syntax_errors=true\n")
        } else {
            format!("{label} outline\n")
        },
    );
    for Outlined { symbol, line } in source.symbols.into_iter().skip(offset - 1) {
        control.check()?;
        let index = symbol.index;
        let text_len = output.text.len();
        symbol_line(&mut output.text, &symbol, &line);
        output.data.symbols.push(symbol);
        output.data.truncated = index < total;
        output.data.next_offset = (index < total).then_some(index + 1);
        if output.data.symbols.len() > count || size(&output)? > limits.max_output_bytes {
            output.data.symbols.pop();
            output.text.truncate(text_len);
            if output.data.symbols.is_empty() {
                return Err(ToolError::LimitExceeded(
                    "one symbol exceeds max_output_bytes".into(),
                ));
            }
            output.data.truncated = true;
            output.data.next_offset = Some(index);
            break;
        }
    }
    if size(&output)? > limits.max_output_bytes {
        return Err(ToolError::LimitExceeded(
            "outline output exceeds max_output_bytes".into(),
        ));
    }
    control.check()?;
    // After the bound: a page that fits stays served for this one line.
    let next_offset = output.data.next_offset.map(|next| next.to_string());
    let revision = Some(output.data.revision.clone());
    roomkit_tools_core::append_facts(
        &mut output.text,
        [("next_offset", next_offset), ("revision", revision)],
    );
    Ok(output)
}

/// One line per symbol, `24 [158-475] ^3 impl Profiles`: its index, range,
/// parent and `signature`, the header on one line without its comments (see
/// [`crate::line`]). A whole signature names the kind and the symbol; a
/// clipped one may end before the declaration, behind a long decorator or
/// attribute, so the line then names both after it. `data` keeps the source
/// header.
fn symbol_line(text: &mut String, symbol: &CodeSymbol, signature: &str) {
    let _ = write!(
        text,
        "{} [{}-{}]",
        symbol.index, symbol.start_line, symbol.end_line
    );
    if let Some(parent) = symbol.parent {
        let _ = write!(text, " ^{parent}");
    }
    if !signature.is_empty() {
        text.push(' ');
        text.push_str(signature);
    }
    if symbol.signature_truncated {
        let _ = write!(
            text,
            " [signature_truncated: {} {:?}]",
            kind(symbol.kind),
            symbol.name
        );
    }
    text.push('\n');
}

/// A kind as the schema spells it.
fn kind(value: SymbolKind) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn size(output: &Output<CodeOutlinePage>) -> Result<usize, ToolError> {
    serde_json::to_vec(output)
        .map(|value| value.len())
        .map_err(|_| ToolError::UnsupportedResource("outline output is not serializable".into()))
}
