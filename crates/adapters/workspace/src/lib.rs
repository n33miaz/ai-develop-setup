//! Read-only [`Tree`] over one folder of the disk. Symbolic links and junctions
//! are neither listed nor read through, the root included; a link above the root
//! is up to the caller. The check and the open are two steps:
//! something that swaps a folder for a link in between is not caught.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use ads_core::graph::scan::{Listed, ListedKind, Listing, Tree};

pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    pub fn new(root: PathBuf) -> Self {
        // Drops a trailing separator, which would make the check follow a link.
        Self {
            root: root.components().collect(),
        }
    }

    /// The path on disk, only when the root is a folder, every part below it
    /// is a plain name and none of them is a link.
    fn plain(&self, relative: &str) -> Option<PathBuf> {
        // Does not follow links, so a link to a folder is not a folder.
        if !fs::symlink_metadata(&self.root).ok()?.is_dir() {
            return None;
        }
        let mut path = self.root.clone();
        for part in relative.split('/').filter(|_| !relative.is_empty()) {
            if matches!(part, "" | "." | "..") || part.contains(['\\', ':']) {
                return None;
            }
            path.push(part);
            if fs::symlink_metadata(&path).ok()?.is_symlink() {
                return None;
            }
        }
        Some(path)
    }
}

impl Tree for Workspace {
    fn list(&self, folder: &str, limit: usize) -> Option<Listing> {
        let mut entries = fs::read_dir(self.plain(folder)?).ok()?;
        let mut listing = Listing::default();
        for entry in entries.by_ref().take(limit) {
            listing.examined += 1;
            match entry.ok().as_ref().and_then(listed) {
                Some(Some(entry)) => listing.entries.push(entry),
                Some(None) => {}
                None => listing.unreadable += 1,
            }
        }
        listing.more = entries.next().is_some();
        Some(listing)
    }

    fn read(&self, path: &str, max_bytes: u64) -> Option<String> {
        let path: &Path = &self.plain(path)?;
        if !fs::symlink_metadata(path).ok()?.is_file() {
            return None;
        }
        let mut text = String::new();
        let file = fs::File::open(path).ok()?;
        let read = file
            .take(max_bytes.saturating_add(1))
            .read_to_string(&mut text)
            .ok()?;
        (read as u64 <= max_bytes).then_some(text)
    }
}

/// `None` when the entry cannot be read, `Some(None)` for a link or any other
/// thing that is neither a file nor a folder.
fn listed(entry: &fs::DirEntry) -> Option<Option<Listed>> {
    // Does not follow links.
    let metadata = entry.metadata().ok()?;
    let kind = if metadata.is_dir() {
        ListedKind::Folder
    } else if metadata.is_file() {
        ListedKind::File
    } else {
        return Some(None);
    };
    let date = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|age| i64::try_from(age.as_secs()).ok());
    Some(Some(Listed {
        name: entry.file_name().into_string().ok()?,
        kind,
        date,
        size: (kind == ListedKind::File).then_some(metadata.len()),
    }))
}
