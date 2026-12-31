//! Whether a path is inside a restricted folder or contains one, compared by text only.

use crate::memory_layers::split_path;

/// Inside a restricted folder or containing one. Paths that cannot be
/// resolved count as restricted. Comparison is lexical: no disk access.
pub(crate) fn touches_restricted(path: &str, restricted: &[String], case_sensitive: bool) -> bool {
    if restricted.is_empty() {
        return false;
    }
    let Some(paths) = readings(path, case_sensitive) else {
        return true;
    };
    restricted.iter().any(|folder| {
        readings(folder, case_sensitive).is_none_or(|folders| {
            paths
                .iter()
                .any(|path| folders.iter().any(|folder| path.overlaps(folder)))
        })
    })
}

/// `/c/dir` is `c:/dir` in POSIX shells on Windows and a folder of the
/// current drive in other programs, so it has both readings. Windows
/// device paths (`//./`, `//?/`) can name any folder and have none.
fn readings(path: &str, case_sensitive: bool) -> Option<Vec<Location>> {
    if is_device_path(path) {
        return None;
    }
    let mut parts = split_path(path, case_sensitive)?;
    for part in &mut parts {
        // Windows drops trailing dots and spaces: `dir.` opens `dir`.
        part.truncate(part.trim_end_matches(['.', ' ']).len());
        if part.is_empty() {
            return None;
        }
        if !case_sensitive {
            // Some letters only meet in uppercase, as in `gate::same_name_loosely`.
            *part = part.to_uppercase().to_lowercase();
        }
    }
    // Drive letters never differ by case.
    let root = parts.remove(0).to_ascii_lowercase();
    if root != "/" {
        return Some(vec![Location {
            drive: Some(root),
            parts,
        }]);
    }
    let mut readings = Vec::new();
    if let Some(letter) = parts
        .first()
        .filter(|part| part.len() == 1 && part.as_bytes()[0].is_ascii_alphabetic())
    {
        readings.push(Location {
            drive: Some(format!("{}:", letter.to_ascii_lowercase())),
            parts: parts[1..].to_vec(),
        });
    }
    readings.push(Location { drive: None, parts });
    Some(readings)
}

struct Location {
    /// `None` when the path does not name one: it may be on any drive.
    drive: Option<String>,
    parts: Vec<String>,
}

impl Location {
    fn overlaps(&self, other: &Self) -> bool {
        (self.drive.is_none() || other.drive.is_none() || self.drive == other.drive)
            && (self.parts.starts_with(&other.parts) || other.parts.starts_with(&self.parts))
    }
}

fn is_device_path(path: &str) -> bool {
    let path = path.trim().replace('\\', "/");
    path.starts_with("//")
        && matches!(
            path.split('/').find(|part| !part.is_empty()),
            Some("." | "?")
        )
}
