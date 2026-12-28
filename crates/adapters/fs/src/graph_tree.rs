//! The workspace as the graph scan of `ads-core` reads it: metadata and bounded text, opened
//! name by name from the root and never through a link or into another mount. Nothing is written.

use std::{fs, path::Path};

use ads_core::gate::AbsPath;
use ads_core::graph::scan::{Listed, ListedKind, Listing, Tree};

use crate::fence::{FenceError, Frame};
use crate::sys::{self, Crossing, Kind, Meta, Node};

/// A read-only view of one workspace folder. On Windows the folder and the ones above it
/// cannot be renamed or moved while this value lives.
pub struct WorkspaceTree {
    node: Node,
    meta: Meta,
    root: AbsPath,
}

impl WorkspaceTree {
    /// Resolves `path`, links above it included, and opens what it resolved to.
    pub fn open(path: &Path) -> Result<Self, FenceError> {
        let resolved = fs::canonicalize(path).map_err(FenceError::unresolved)?;
        let frame = Frame::from_resolved(resolved)?;
        let node = frame.open(&mut |_| {})?;
        let meta = node.meta().map_err(FenceError::unresolved)?;
        let root = AbsPath::parse(&frame.text_of(&[])).map_err(|_| FenceError::NotLocal)?;
        Ok(Self { node, meta, root })
    }

    /// The resolved root, for [`ads_core::graph::scan::Place`].
    pub fn root(&self) -> &AbsPath {
        &self.root
    }

    /// What `node` is, unless it is on another mount than the root.
    fn inside(&self, node: &Node) -> Option<(Kind, Meta)> {
        let meta = node.meta().ok()?;
        let crossed = sys::crossing(&self.meta.mount, &meta.mount) == Crossing::Crossed;
        meta.kind.filter(|_| !crossed).map(|kind| (kind, meta))
    }

    fn folder(&self, path: &str) -> Option<Node> {
        let mut node = self.node.again().ok()?;
        for name in path.split('/').filter(|_| !path.is_empty()) {
            node = node.listed(name).ok()?;
            if !matches!(self.inside(&node), Some((Kind::Dir, _))) {
                return None;
            }
        }
        Some(node)
    }
}

impl Tree for WorkspaceTree {
    fn list(&self, folder: &str, limit: usize) -> Option<Listing> {
        let node = self.folder(folder)?;
        let mut names = node.names_limited(limit).ok()?;
        let mut listing = Listing {
            more: names.len() > limit,
            ..Listing::default()
        };
        names.truncate(limit);
        listing.examined = names.len();
        for name in names {
            let entry = node.listed(&name).ok();
            let Some(entry) = entry else {
                listing.unreadable += 1;
                listing.left_out.push(name);
                continue;
            };
            let (kind, size) = match self.inside(&entry) {
                Some((Kind::Dir, _)) => (ListedKind::Folder, None),
                Some((Kind::File, meta)) => (ListedKind::File, Some(meta.size)),
                _ => {
                    listing.left_out.push(name);
                    continue;
                }
            };
            let date = entry.modified().ok().flatten();
            listing.entries.push(Listed {
                name,
                kind,
                date,
                size,
            });
        }
        Some(listing)
    }

    fn read(&self, path: &str, max_bytes: u64) -> Option<String> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let bytes = self.folder(folder)?.read_file(name, max_bytes).ok()?;
        String::from_utf8(bytes).ok()
    }
}
