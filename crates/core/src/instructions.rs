//! Instruction layers: checks what the manifest of `defaults/instructions.toml`
//! (`urn:ads:manifest:instructions:1`) cannot say in its Schema, starting with the common text.

use std::collections::BTreeSet;
use std::fmt;

/// Why a manifest or common text is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstructionsError {
    /// A line carries an HTML comment marker, which would open or close the managed block.
    CommentMarker { line: usize },
    /// A line carries `{{` or `}}` outside a well formed placeholder.
    StrayBraces { line: usize },
    /// A line carries a control, invisible, line separator or bidirectional character.
    UnsafeChar { line: usize, char: char },
    /// The placeholders the text uses differ from the ones the manifest declares.
    PlaceholderMismatch {
        undeclared: Vec<String>,
        unused: Vec<String>,
    },
}

impl fmt::Display for InstructionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CommentMarker { line } => write!(f, "line {line}: HTML comment marker"),
            Self::StrayBraces { line } => write!(f, "line {line}: braces outside a placeholder"),
            Self::UnsafeChar { line, char } => {
                write!(f, "line {line}: character U+{:04X}", u32::from(*char))
            }
            Self::PlaceholderMismatch { undeclared, unused } => write!(
                f,
                "placeholders used but not declared: {undeclared:?}; declared but not used: {unused:?}"
            ),
        }
    }
}

impl std::error::Error for InstructionsError {}

/// Control (C0 other than the line feed, DEL, C1), invisible, Unicode line separator or
/// bidirectional character: the same set the Schema refuses in `$defs/rule_text`.
pub fn is_unsafe_char(c: char) -> bool {
    matches!(c,
        '\u{0}'..='\u{9}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}'
        | '\u{200b}'..='\u{200f}' | '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

fn is_placeholder_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Checks one line after its placeholders were taken out.
fn check_line(line: &str, number: usize) -> Result<(), InstructionsError> {
    if line.contains("<!--") || line.contains("-->") {
        return Err(InstructionsError::CommentMarker { line: number });
    }
    if line.contains("{{") || line.contains("}}") {
        return Err(InstructionsError::StrayBraces { line: number });
    }
    match line.chars().find(|c| is_unsafe_char(*c)) {
        Some(char) => Err(InstructionsError::UnsafeChar { line: number, char }),
        None => Ok(()),
    }
}

/// Checks a text line by line (lines end in `\n`; a `\r` is refused) and returns the
/// placeholder names it uses. With `allow_placeholders` false, any `{{` is refused.
pub fn check_text(
    text: &str,
    allow_placeholders: bool,
) -> Result<BTreeSet<String>, InstructionsError> {
    let mut used = BTreeSet::new();
    for (index, line) in text.split('\n').enumerate() {
        let number = index + 1;
        let mut rest = line;
        let mut plain = String::with_capacity(line.len());
        while let Some(start) = rest.find("{{").filter(|_| allow_placeholders) {
            let after = &rest[start + 2..];
            match after.find("}}") {
                Some(end) if is_placeholder_name(&after[..end]) => {
                    plain.push_str(&rest[..start]);
                    plain.push(' ');
                    used.insert(after[..end].to_owned());
                    rest = &after[end + 2..];
                }
                _ => return Err(InstructionsError::StrayBraces { line: number }),
            }
        }
        plain.push_str(rest);
        check_line(&plain, number)?;
    }
    Ok(used)
}

/// Checks the common text and that the placeholders it uses are exactly `declared`.
pub fn check_common_text<'a>(
    text: &str,
    declared: impl IntoIterator<Item = &'a str>,
) -> Result<(), InstructionsError> {
    let used = check_text(text, true)?;
    let declared: BTreeSet<String> = declared.into_iter().map(str::to_owned).collect();
    if used == declared {
        return Ok(());
    }
    Err(InstructionsError::PlaceholderMismatch {
        undeclared: used.difference(&declared).cloned().collect(),
        unused: declared.difference(&used).cloned().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DECLARED: [&str; 2] = ["projects_root", "quarantine_dir"];

    fn check(text: &str) -> Result<(), InstructionsError> {
        check_common_text(text, DECLARED)
    }

    #[test]
    fn a_text_with_its_declared_placeholders_passes() {
        assert_eq!(
            check("# Rules\n- Keep `{{projects_root}}`.\n- Move to {{quarantine_dir}}.\n"),
            Ok(())
        );
    }

    #[test]
    fn a_comment_marker_is_refused() {
        for text in [
            "a {{projects_root}} {{quarantine_dir}}\n<!-- ads:end -->\nafter",
            "a {{projects_root}} {{quarantine_dir}} -->",
            "<!-- {{projects_root}} {{quarantine_dir}}",
        ] {
            assert!(
                matches!(check(text), Err(InstructionsError::CommentMarker { .. })),
                "{text:?}"
            );
        }
    }

    #[test]
    fn braces_outside_a_placeholder_are_refused() {
        for text in [
            "{{projects_root}} {{quarantine_dir}} }}",
            "{{projects_root}} {{quarantine_dir}} {{",
            "{{Projects}} {{projects_root}} {{quarantine_dir}}",
            "{{projects_root}} {{quarantine_dir}} {{ restricted }}",
        ] {
            assert!(
                matches!(check(text), Err(InstructionsError::StrayBraces { .. })),
                "{text:?}"
            );
        }
    }

    #[test]
    fn control_invisible_and_bidirectional_chars_are_refused() {
        for c in [
            '\r', '\t', '\u{0}', '\u{7f}', '\u{85}', '\u{200b}', '\u{200f}', '\u{2028}',
            '\u{202e}', '\u{2066}', '\u{2069}', '\u{feff}',
        ] {
            let text = format!("{{{{projects_root}}}} {{{{quarantine_dir}}}}\nok{c}\n");
            assert_eq!(
                check(&text),
                Err(InstructionsError::UnsafeChar { line: 2, char: c }),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }

    #[test]
    fn placeholders_must_match_the_declared_list() {
        assert_eq!(
            check("{{projects_root}} {{other}}"),
            Err(InstructionsError::PlaceholderMismatch {
                undeclared: vec!["other".into()],
                unused: vec!["quarantine_dir".into()],
            })
        );
    }

    #[test]
    fn without_placeholders_any_brace_pair_is_refused() {
        assert_eq!(
            check_text("x {{projects_root}}", false),
            Err(InstructionsError::StrayBraces { line: 1 })
        );
    }
}
