//! Read-only [`Tree`] over one folder of the disk. Symbolic links and junctions
//! are neither listed nor read through, the root included, and only their names
//! are reported; a link above the root is up to the caller. The check and the
//! open are two steps: something that swaps a folder for a link in between is not caught.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use ads_core::graph::scan::{Listed, ListedKind, Listing, Tree};

pub mod export;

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
            let Ok(entry) = entry else {
                listing.unreadable += 1;
                continue;
            };
            let name = entry.file_name().into_string().ok();
            // Does not follow links.
            match (name, entry.metadata()) {
                (name, Ok(metadata)) if !metadata.is_dir() && !metadata.is_file() => {
                    listing.left_out.extend(name);
                }
                (Some(name), Ok(metadata)) => listing.entries.push(listed(name, &metadata)),
                (name, _) => {
                    listing.unreadable += 1;
                    listing.left_out.extend(name);
                }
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

/// `metadata` is of a file or a folder.
fn listed(name: String, metadata: &fs::Metadata) -> Listed {
    let kind = match metadata.is_dir() {
        true => ListedKind::Folder,
        false => ListedKind::File,
    };
    let date = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|age| i64::try_from(age.as_secs()).ok());
    Listed {
        name,
        kind,
        date,
        size: (kind == ListedKind::File).then_some(metadata.len()),
    }
}
