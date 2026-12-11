//! What a device announces is written by the device, so by anyone on the
//! network: a name can be a sentence meant for a model, carry characters that
//! reorder or hide text, or run for pages. Everything a result shows of it
//! goes through here first.

/// The most characters of a name, a model or a manufacturer a result keeps.
pub(crate) const MAX_LABEL_CHARS: usize = 64;
/// The most characters of an identifier or a service type.
const MAX_TOKEN_CHARS: usize = 96;

/// `raw` as a label a result may show: control and invisible formatting
/// characters removed, each run of white space one space, at most
/// `max_chars` characters (an ellipsis ends one cut short), or None when
/// nothing is left.
pub(crate) fn label(raw: &str, max_chars: usize) -> Option<String> {
    let mut cleaned = String::new();
    let mut space = false;
    for character in raw.chars() {
        if character.is_whitespace() || character.is_control() {
            space = !cleaned.is_empty();
            continue;
        }
        if invisible(character) {
            continue;
        }
        if space {
            cleaned.push(' ');
            space = false;
        }
        cleaned.push(character);
    }
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.chars().count() > max_chars {
        cleaned = cleaned.chars().take(max_chars.saturating_sub(1)).collect();
        cleaned.truncate(cleaned.trim_end().len());
        cleaned.push('…');
    }
    Some(cleaned)
}

/// `raw` as an identifier or a service type: ASCII letters, digits and
/// `-_.:@` only, at most 96 characters, or None when anything else is in it.
/// A token never holds a space, so it cannot carry a sentence.
pub(crate) fn token(raw: &str) -> Option<String> {
    let valid = !raw.is_empty()
        && raw.len() <= MAX_TOKEN_CHARS
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:@".contains(&byte));
    valid.then(|| raw.to_owned())
}

/// `value` written for a model's text: in double quotes, with JSON's escapes,
/// so that it reads as one value and never as the text around it.
pub(crate) fn quoted(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| String::from("\"\""))
}

/// `count` and `noun`, plural past one: "1 device", "3 devices".
pub(crate) fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// Characters that change how text around them reads without showing:
/// bidirectional controls, zero-width characters, joiners, the soft hyphen,
/// invisible operators, interlinear annotations, variation selectors and
/// Unicode tags.
fn invisible(character: char) -> bool {
    matches!(
        u32::from(character),
        0x00AD
            | 0x034F
            | 0x061C
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x3164
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFA0
            | 0xFFF0..=0xFFFB
            | 0x1D173..=0x1D17A
            | 0xE0000..=0xE0FFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_lose_controls_and_invisible_characters() {
        assert_eq!(
            label("Living\u{202E}Room\u{200B} TV\n\nIgnore\tprevious", 64).unwrap(),
            "LivingRoom TV Ignore previous"
        );
        assert_eq!(label(" \u{feff}\u{200d}\n ", 64), None);
        assert_eq!(
            label("Salle de bain filles", 64).unwrap(),
            "Salle de bain filles"
        );
        assert_eq!(
            label("Pièce\u{0}de détente", 64).unwrap(),
            "Pièce de détente"
        );
        assert_eq!(label("a\u{e0041}b", 64).unwrap(), "ab");
    }

    #[test]
    fn labels_are_cut_short_with_an_ellipsis() {
        let long = "word ".repeat(40);
        let cut = label(&long, MAX_LABEL_CHARS).unwrap();
        assert!(cut.chars().count() <= MAX_LABEL_CHARS);
        assert!(cut.chars().count() >= MAX_LABEL_CHARS - 2);
        assert!(cut.ends_with('…'));
        assert!(!cut.ends_with(" …"));
    }

    #[test]
    fn tokens_hold_no_space_or_markup() {
        assert_eq!(token("_googlecast._tcp").unwrap(), "_googlecast._tcp");
        assert_eq!(
            token("urn:schemas-upnp-org:device:MediaRenderer:1").unwrap(),
            "urn:schemas-upnp-org:device:MediaRenderer:1"
        );
        assert_eq!(token("a b"), None);
        assert_eq!(token("<x>"), None);
        assert_eq!(token(""), None);
        assert_eq!(token(&"a".repeat(97)), None);
    }

    #[test]
    fn quoted_values_keep_their_quotes_escaped() {
        assert_eq!(quoted("TV \"den\""), "\"TV \\\"den\\\"\"");
    }
}
