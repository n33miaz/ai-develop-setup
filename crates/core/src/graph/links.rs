//! The `link` and `path` edge targets of one Markdown text, without reading any file.

use super::{LinkKind, relative_path, scan};

/// Workspace-relative targets of the links and cited paths in `text`, the file at
/// `source`. Inline code comes before links on the same line. Empty when
/// `source` is not itself a path inside the workspace.
pub fn link_targets(source: &str, text: &str) -> Vec<(LinkKind, String)> {
    let Some(source) = relative_path(source, usize::MAX) else {
        return Vec::new();
    };
    scan::references(&source, text, usize::MAX)
        .files()
        .filter_map(|(kind, path)| Some((kind, relative_path(path, usize::MAX)?)))
        .collect()
}
