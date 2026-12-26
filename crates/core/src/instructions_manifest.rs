//! Instruction manifest: checks what the manifest of `defaults/instructions.toml`
//! (`urn:ads:manifest:instructions:1`) cannot say in its Schema and renders the common text.

use crate::gate::same_name_loosely;
use std::collections::BTreeSet;
use std::fmt;

use ads_contracts::{
    CommonAbspathV2, ManifestInstructionsV1, ManifestInstructionsV1TargetsItem,
    ManifestInstructionsV1TargetsItemId as TargetId,
};

use crate::instructions::{BEGIN_PREFIX, END_MARKER, Tool};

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
    /// The authorship mode is not one the manifest has a text for.
    UnknownAuthorshipMode { mode: String },
    /// A declared placeholder has no value the renderer knows how to fill.
    MissingValue { name: String },
    /// A placeholder value carries a line break, which would add instruction lines.
    ValueLineBreak { name: String },
    /// The rendered text is over `limits.rendered_max_bytes`; it is refused, never cut.
    TooLarge { bytes: usize, limit: usize },
    /// Two targets share an `id`.
    RepeatedTarget { id: String },
    /// Two targets share a `file_name`, compared without case as Windows does.
    RepeatedFileName { file_name: String },
    /// A marker differs from the one the renderer writes and the drift check looks for.
    MarkerMismatch { marker: &'static str },
    /// A target's `file_name` is not the one fixed for its tool.
    FileNameMismatch { id: String, file_name: String },
    /// A path to be listed carries a backtick, which would close its code span.
    BacktickInPath,
    /// A path value carries a backtick, which would close the code span the common text puts it in.
    BacktickInValue { name: &'static str },
    /// A path value is, is inside or carries whole a restricted path the target does not list.
    RestrictedPathInValue { name: &'static str },
    /// The manifest has no target with this `id`.
    UnknownTarget { id: &'static str },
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
            Self::UnknownAuthorshipMode { mode } => {
                write!(f, "no authorship text for mode {mode:?}")
            }
            Self::MissingValue { name } => write!(f, "placeholder {name:?} has no value"),
            Self::ValueLineBreak { name } => write!(f, "value of {name:?} has a line break"),
            Self::TooLarge { bytes, limit } => {
                write!(f, "rendered text has {bytes} bytes, over the {limit} limit")
            }
            Self::RepeatedTarget { id } => write!(f, "target {id:?} appears more than once"),
            Self::RepeatedFileName { file_name } => {
                write!(f, "file name {file_name:?} appears more than once")
            }
            Self::MarkerMismatch { marker } => {
                write!(f, "{marker} marker differs from the managed block marker")
            }
            Self::FileNameMismatch { id, file_name } => {
                write!(f, "target {id:?} cannot use file name {file_name:?}")
            }
            Self::BacktickInPath => write!(f, "a listed restricted path has a backtick"),
            Self::BacktickInValue { name } => write!(f, "value of {name:?} has a backtick"),
            Self::RestrictedPathInValue { name } => {
                write!(f, "value of {name:?} overlaps a restricted path")
            }
            Self::UnknownTarget { id } => write!(f, "the manifest has no target {id:?}"),
        }
    }
}

impl std::error::Error for InstructionsError {}

/// Control (C0 other than the line feed, DEL, C1), invisible, Unicode line separator or
/// bidirectional character: the same set the Schema refuses in `$defs/rule_text`.
pub fn is_unsafe_char(c: char) -> bool {
    matches!(c,
        '\u{0}'..='\u{9}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}'
        | '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
        | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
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

/// The file each tool loads, from the closed table of the managed block (ADR 0031).
fn tool_of(id: TargetId) -> Tool {
    match id {
        TargetId::Claude => Tool::Claude,
        TargetId::Codex => Tool::Agents,
        TargetId::Gemini => Tool::Gemini,
    }
}

/// Checks what the Schema leaves open: the markers are the ones the renderer and the drift
/// check use, each target `id` and `file_name` appears once, and the name is the tool's own.
pub fn check_manifest(manifest: &ManifestInstructionsV1) -> Result<(), InstructionsError> {
    let markers = &manifest.markers;
    if markers.begin.as_str() != format!("{BEGIN_PREFIX}{{{{version}}}} -->") {
        return Err(InstructionsError::MarkerMismatch { marker: "begin" });
    }
    if markers.end.as_str() != END_MARKER {
        return Err(InstructionsError::MarkerMismatch { marker: "end" });
    }
    let mut ids = BTreeSet::new();
    let mut file_names = BTreeSet::new();
    for target in manifest.targets.as_slice() {
        if !ids.insert(target.id.as_str()) {
            return Err(InstructionsError::RepeatedTarget {
                id: target.id.as_str().to_owned(),
            });
        }
        if !file_names.insert(target.file_name.as_str().to_ascii_lowercase()) {
            return Err(InstructionsError::RepeatedFileName {
                file_name: target.file_name.as_str().to_owned(),
            });
        }
        if target.file_name.as_str() != tool_of(target.id).file_name() {
            return Err(InstructionsError::FileNameMismatch {
                id: target.id.as_str().to_owned(),
                file_name: target.file_name.as_str().to_owned(),
            });
        }
    }
    Ok(())
}

/// Placeholder values that do not come from the manifest.
#[derive(Debug, Clone, Copy)]
pub struct RenderInput<'a> {
    pub projects_root: &'a CommonAbspathV2,
    pub quarantine_dir: &'a CommonAbspathV2,
    /// Value of the authorship source key: `agent-author`, `executor` or `none`.
    pub authorship_mode: &'a str,
}

fn authorship_rule<'a>(
    manifest: &'a ManifestInstructionsV1,
    mode: &str,
) -> Result<&'a str, InstructionsError> {
    let rules = &manifest.authorship.rules;
    match mode {
        "agent-author" => Ok(rules.agent_author.as_str()),
        "executor" => Ok(rules.executor.as_str()),
        "none" => Ok(rules.none.as_str()),
        _ => Err(InstructionsError::UnknownAuthorshipMode {
            mode: mode.to_owned(),
        }),
    }
}

fn restricted_notice(
    manifest: &ManifestInstructionsV1,
    target: &ManifestInstructionsV1TargetsItem,
) -> Result<String, InstructionsError> {
    let paths = manifest.restricted_paths.as_slice();
    if !target.restricted_notice || paths.is_empty() {
        return Ok(String::new());
    }
    let mut notice = manifest.restricted_notice.text.as_str().to_owned();
    if target.restricted_paths_in_text {
        for (index, path) in paths.iter().enumerate() {
            if path.as_str().contains('`') {
                return Err(InstructionsError::BacktickInPath);
            }
            notice.push_str(if index == 0 { " `" } else { "; `" });
            notice.push_str(path.as_str());
            notice.push('`');
        }
    }
    Ok(notice)
}

/// Components of an absolute path, with `/` and `\` as separators and empty ones dropped, so a
/// trailing or repeated separator does not count.
fn components(path: &str, fold_case: bool) -> Vec<String> {
    path.split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            if fold_case {
                part.to_lowercase()
            } else {
                part.to_owned()
            }
        })
        .collect()
}

fn is_windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Components in lower case with a drive always as `c:`: `/c` at the start and `/mnt/c` anywhere are
/// the spellings POSIX shells on Windows give it.
fn drive_components(path: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for part in components(path, true) {
        let is_letter = part.len() == 1 && part.as_bytes()[0].is_ascii_alphabetic();
        let after_mnt = found.last().is_some_and(|last| last == "mnt");
        if is_letter && (found.is_empty() || after_mnt) {
            if after_mnt {
                found.pop();
            }
            found.push(format!("{part}:"));
        } else {
            found.push(part);
        }
    }
    found
}

fn carries(value: &[String], restricted: &[String], fold_case: bool) -> bool {
    let same = |(mine, theirs): (&String, &String)| {
        if fold_case {
            same_name_loosely(mine, theirs)
        } else {
            mine == theirs
        }
    };
    restricted.is_empty()
        || value
            .windows(restricted.len())
            .any(|run| run.iter().zip(restricted).all(same))
}

/// True when `value` is `restricted`, is inside it or carries it whole: the restricted components
/// appear in a row in the value. A sibling with the same prefix (`/work/ab` for `/work/a`) and a
/// parent folder do not overlap. Case is ignored when either path is a Windows path. A restricted
/// path on a drive is also found in its other spellings (`C:\work`, `/c/work`, `/mnt/c/work`),
/// without case.
fn overlaps(value: &str, restricted: &str) -> bool {
    let fold_case = is_windows_path(value) || is_windows_path(restricted);
    if carries(
        &components(value, fold_case),
        &components(restricted, fold_case),
        fold_case,
    ) {
        return true;
    }
    let restricted = drive_components(restricted);
    restricted
        .first()
        .is_some_and(|first| is_windows_path(first))
        && carries(&drive_components(value), &restricted, true)
}

/// Refuses a path value that would close its code span or print a restricted path the target
/// does not list.
fn check_path_value(
    manifest: &ManifestInstructionsV1,
    target: &ManifestInstructionsV1TargetsItem,
    name: &'static str,
    value: &CommonAbspathV2,
) -> Result<(), InstructionsError> {
    let value = value.as_str();
    if value.contains('`') {
        return Err(InstructionsError::BacktickInValue { name });
    }
    if target.restricted_notice && target.restricted_paths_in_text {
        return Ok(());
    }
    let restricted = manifest.restricted_paths.as_slice();
    if restricted.iter().any(|path| overlaps(value, path.as_str())) {
        return Err(InstructionsError::RestrictedPathInValue { name });
    }
    Ok(())
}

/// Renders `common` for the manifest target `id`: the target and its flags come from the checked
/// manifest, never from the caller. Each placeholder is replaced once, in a single pass, so a value
/// is never read again as text to replace; the result is checked like the common text and refused,
/// not cut, when it is over the size limit.
pub fn render(
    manifest: &ManifestInstructionsV1,
    common: &str,
    id: TargetId,
    input: &RenderInput<'_>,
) -> Result<String, InstructionsError> {
    check_manifest(manifest)?;
    let target = manifest
        .targets
        .as_slice()
        .iter()
        .find(|target| target.id == id)
        .ok_or(InstructionsError::UnknownTarget { id: id.as_str() })?;
    let declared = manifest
        .common
        .placeholders
        .as_slice()
        .iter()
        .map(|p| p.as_str());
    check_common_text(common, declared)?;
    check_path_value(manifest, target, "projects_root", input.projects_root)?;
    check_path_value(manifest, target, "quarantine_dir", input.quarantine_dir)?;
    let rule = authorship_rule(manifest, input.authorship_mode)?;
    let notice = restricted_notice(manifest, target)?;
    let value_of = |name: &str| -> Result<&str, InstructionsError> {
        let value = match name {
            "projects_root" => input.projects_root.as_str(),
            "quarantine_dir" => input.quarantine_dir.as_str(),
            "authorship_rule" => rule,
            "restricted_notice" => notice.as_str(),
            _ => {
                return Err(InstructionsError::MissingValue {
                    name: name.to_owned(),
                });
            }
        };
        if value.contains(['\n', '\r']) {
            return Err(InstructionsError::ValueLineBreak {
                name: name.to_owned(),
            });
        }
        Ok(value)
    };

    let mut text = String::with_capacity(common.len());
    let mut rest = common;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let end = after.find("}}").expect("checked by check_common_text");
        text.push_str(&rest[..start]);
        text.push_str(value_of(&after[..end])?);
        rest = &after[end + 2..];
    }
    text.push_str(rest);
    check_text(&text, false)?;
    let limit = manifest.limits.rendered_max_bytes.get() as usize;
    if text.len() > limit {
        return Err(InstructionsError::TooLarge {
            bytes: text.len(),
            limit,
        });
    }
    Ok(text)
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
    fn overlap_compares_whole_components_with_either_separator() {
        for (value, restricted) in [
            ("/work/a", "/work/a"),
            ("/work/a/", "/work/a"),
            ("/work/a", "/work/a/"),
            ("/work//a/b", "/work/a"),
            ("/work/a/b", r"\work\a"),
            ("/mnt/work/a/b", "/work/a"),
            (r"C:\Work\A\b", r"c:\work\a"),
            ("/any", "/"),
        ] {
            assert!(overlaps(value, restricted), "{value:?} {restricted:?}");
        }
        for (value, restricted) in [
            ("/work/ab", "/work/a"),
            ("/work/a", "/work/ab"),
            ("/work", "/work/a"),
            ("/Work/A", "/work/a"),
            (r"C:\work\ab", r"C:\work\a"),
        ] {
            assert!(!overlaps(value, restricted), "{value:?} {restricted:?}");
        }
    }

    #[test]
    fn overlap_reads_the_posix_spellings_of_a_drive() {
        for (value, restricted) in [
            ("/mnt/c/work/a", r"C:\work\a"),
            ("/c/Work/A/b", r"C:\work\a"),
            (r"C:\Work\A", "/mnt/c/work/a"),
            (r"C:\work\a\b", "/c/work/a"),
            ("/c/work/a", "/mnt/C/work/a"),
            ("/mnt/c/work/a", "/c/Work/a"),
            ("/mnt/d", r"D:\"),
            ("/d/any", r"D:\"),
            ("/x/c/work/a", "/c/work/a"),
        ] {
            assert!(overlaps(value, restricted), "{value:?} {restricted:?}");
        }
        for (value, restricted) in [
            ("/mnt/d/work/a", r"C:\work\a"),
            ("/mnt/c/work/ab", r"C:\work\a"),
            ("/mnt/c/work", r"C:\work\a"),
            ("/home/c/work/a", r"C:\work\a"),
            ("/home/d/x", r"D:\"),
            ("/mnt/data/work/a", r"D:\work\a"),
            ("/mnt/c/Work/A", "/work/a"),
            ("/mnt/work/a", "/mnt/Work/a"),
            ("/work/a", "/mnt/work/a"),
        ] {
            assert!(!overlaps(value, restricted), "{value:?} {restricted:?}");
        }
    }

    #[test]
    fn without_placeholders_any_brace_pair_is_refused() {
        assert_eq!(
            check_text("x {{projects_root}}", false),
            Err(InstructionsError::StrayBraces { line: 1 })
        );
    }
}
