use std::ops::ControlFlow;
use std::time::Instant;

use roomkit_tools_core::ToolError;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use tree_sitter::{Node, ParseOptions, Parser};

use crate::{CodeLanguage, CodeOutlineInput, CodeOutlineLimits, CodeSymbol, SymbolKind};

pub(crate) struct Control {
    pub(crate) token: CancellationToken,
    pub(crate) deadline: Instant,
}

impl Control {
    pub(crate) fn check(&self) -> Result<(), ToolError> {
        if self.token.is_cancelled() {
            Err(ToolError::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(ToolError::LimitExceeded(
                "code outline deadline exceeded".into(),
            ))
        } else {
            Ok(())
        }
    }
}

/// A definition, and its signature as the outline's text shows it.
pub(crate) struct Outlined {
    pub(crate) symbol: CodeSymbol,
    pub(crate) line: String,
}

pub(crate) struct SourceOutline {
    pub(crate) symbols: Vec<Outlined>,
    pub(crate) revision: String,
    pub(crate) syntax_errors: bool,
}

pub(crate) fn validate_revision(expected: Option<&str>) -> Result<(), ToolError> {
    if let Some(value) = expected {
        let digest = value.strip_prefix("sha256:").ok_or_else(invalid_revision)?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(invalid_revision());
        }
    }
    Ok(())
}

fn invalid_revision() -> ToolError {
    ToolError::InvalidInput(
        "expected_revision must be sha256: followed by 64 lowercase hexadecimal digits".into(),
    )
}

pub(crate) fn outline(
    text: &str,
    language: CodeLanguage,
    input: &CodeOutlineInput,
    limits: CodeOutlineLimits,
    control: &Control,
) -> Result<SourceOutline, ToolError> {
    control.check()?;
    let revision = roomkit_tools_core::revision::sha256(&Sha256::digest(text.as_bytes()));
    if input
        .expected_revision
        .as_ref()
        .is_some_and(|expected| expected != &revision)
    {
        return Err(ToolError::AccessRefused(
            "source changed since expected_revision; read or outline it again".into(),
        ));
    }
    // A UTF-8 BOM is not source syntax; it still participates in the revision.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut parser = Parser::new();
    let grammar = match language {
        CodeLanguage::Rust => tree_sitter_rust::LANGUAGE.into(),
        CodeLanguage::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        CodeLanguage::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        CodeLanguage::Python => tree_sitter_python::LANGUAGE.into(),
    };
    parser
        .set_language(&grammar)
        .map_err(|_| ToolError::UnsupportedResource("incompatible source grammar".into()))?;
    let mut progress = |_: &tree_sitter::ParseState| {
        if control.check().is_err() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let options = ParseOptions::new().progress_callback(&mut progress);
    let tree = parser.parse_with_options(
        &mut |offset, _| text.as_bytes().get(offset..).unwrap_or_default(),
        None,
        Some(options),
    );
    control.check()?;
    let tree = tree.ok_or_else(|| {
        ToolError::UnsupportedResource("source parser did not produce a tree".into())
    })?;
    let symbols = walk(tree.root_node(), text, limits, control)?;
    Ok(SourceOutline {
        symbols,
        revision,
        syntax_errors: tree.root_node().has_error(),
    })
}

fn walk(
    root: Node<'_>,
    text: &str,
    limits: CodeOutlineLimits,
    control: &Control,
) -> Result<Vec<Outlined>, ToolError> {
    let mut cursor = root.walk();
    let mut depth = 0;
    let mut visited = 0;
    let mut scopes: Vec<(usize, usize, SymbolKind)> = Vec::new();
    let mut symbols = Vec::new();
    'walk: loop {
        control.check()?;
        visited += 1;
        if visited > limits.max_scan_nodes || depth > limits.max_depth {
            return Err(ToolError::LimitExceeded(
                "syntax traversal exceeds max_scan_nodes or max_depth".into(),
            ));
        }
        while scopes.last().is_some_and(|scope| scope.0 >= depth) {
            scopes.pop();
        }
        let parent = scopes.last().map(|scope| (scope.1, scope.2));
        if let Some(outlined) = definition(cursor.node(), text, parent, symbols.len() + 1, limits)?
        {
            if symbols.len() >= limits.max_scan_symbols {
                return Err(ToolError::LimitExceeded(
                    "source exceeds max_scan_symbols".into(),
                ));
            }
            scopes.push((depth, outlined.symbol.index, outlined.symbol.kind));
            symbols.push(outlined);
        }
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
            depth -= 1;
        }
    }
    Ok(symbols)
}

fn definition(
    node: Node<'_>,
    text: &str,
    parent: Option<(usize, SymbolKind)>,
    index: usize,
    limits: CodeOutlineLimits,
) -> Result<Option<Outlined>, ToolError> {
    let callable = node.child_by_field_name("value").filter(|value| {
        node.kind() == "variable_declarator"
            && matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            )
    });
    let kind = match node.kind() {
        "variable_declarator" if callable.is_some() => SymbolKind::Function,
        "function_declaration" | "function_signature" | "generator_function_declaration" => {
            SymbolKind::Function
        }
        "method_definition" | "method_signature" | "abstract_method_signature" => {
            SymbolKind::Method
        }
        "interface_declaration" => SymbolKind::Interface,
        "class_declaration" | "abstract_class_declaration" => SymbolKind::Class,
        "enum_declaration" => SymbolKind::Enum,
        "type_alias_declaration" => SymbolKind::TypeAlias,
        "internal_module" => SymbolKind::Module,
        "function_item" | "function_signature_item" | "function_definition" => {
            if parent.is_some_and(|(_, kind)| {
                matches!(
                    kind,
                    SymbolKind::Class | SymbolKind::Impl | SymbolKind::Trait
                )
            }) {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            }
        }
        "class_definition" => SymbolKind::Class,
        "struct_item" => SymbolKind::Struct,
        "enum_item" => SymbolKind::Enum,
        "trait_item" => SymbolKind::Trait,
        "impl_item" => SymbolKind::Impl,
        "mod_item" => SymbolKind::Module,
        "type_item" => SymbolKind::TypeAlias,
        _ => return Ok(None),
    };
    let name_node = node.child_by_field_name(if kind == SymbolKind::Impl {
        "type"
    } else {
        "name"
    });
    let Some(name_node) = name_node.filter(|n| !n.is_missing()) else {
        return Ok(None);
    };
    let name = slice(text, name_node.start_byte(), name_node.end_byte())?;
    if name.len() > limits.max_signature_bytes {
        return Err(ToolError::LimitExceeded(
            "definition name exceeds max_signature_bytes".into(),
        ));
    }
    let declaration = node
        .parent()
        .filter(|p| {
            callable.is_some()
                && matches!(p.kind(), "lexical_declaration" | "variable_declaration")
                && p.named_child_count() == 1
        })
        .unwrap_or(node);
    let start = header_start(declaration);
    let header_end = callable
        .unwrap_or(node)
        .child_by_field_name("body")
        .map_or(node.end_byte(), |body| body.start_byte());
    let header = slice(text, start.start_byte(), header_end)?.trim_end();
    let mut end = header.len().min(limits.max_signature_bytes);
    while !header.is_char_boundary(end) {
        end -= 1;
    }
    let position = node.end_position();
    let end_line = position.row + usize::from(position.column != 0 || position.row == 0);
    let symbol = CodeSymbol {
        index,
        parent: parent.map(|(index, _)| index),
        kind,
        name: name.into(),
        signature: slice(header, 0, end)?.into(),
        signature_truncated: end < header.len(),
        start_line: range_start(start).start_position().row + 1,
        end_line,
    };
    let line = crate::line::one_line(text, start, start.start_byte() + end);
    Ok(Some(Outlined { symbol, line }))
}

/// Include the decorators, declaration modifiers and attributes that introduce the item.
fn header_start(mut node: Node<'_>) -> Node<'_> {
    while let Some(parent) = node.parent().filter(|parent| {
        matches!(
            parent.kind(),
            "decorated_definition" | "export_statement" | "ambient_declaration"
        )
    }) {
        node = parent;
    }
    preceding(node, |n| n.kind() == "attribute_item")
}

/// Where a definition's lines start: before its header, the Rust attributes
/// and outer doc comments written before it, in any order. Rust attaches
/// both to the item; a plain comment is not part of it.
fn range_start(header: Node<'_>) -> Node<'_> {
    preceding(header, |n| match n.kind() {
        "attribute_item" => true,
        "line_comment" | "block_comment" => n.child_by_field_name("outer").is_some(),
        _ => false,
    })
}

/// The first of the siblings right before `node` that `attached` accepts.
fn preceding<'a>(mut node: Node<'a>, attached: impl Fn(&Node<'a>) -> bool) -> Node<'a> {
    while let Some(previous) = node.prev_named_sibling().filter(&attached) {
        node = previous;
    }
    node
}

fn slice(text: &str, start: usize, end: usize) -> Result<&str, ToolError> {
    text.get(start..end).ok_or_else(|| {
        ToolError::UnsupportedResource("invalid source byte range from parser".into())
    })
}
