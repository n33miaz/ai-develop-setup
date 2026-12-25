//! Two private folders and a link in the way to one of them, for the tests of the held folder.

use ads_private_dir::ControlDir;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) struct Links {
    /// Where `held` leads at first, and where it leads after `change`.
    pub(crate) first: PathBuf,
    pub(crate) second: PathBuf,
    /// A path to the first folder, through a link.
    pub(crate) held: PathBuf,
    link: PathBuf,
}

impl Links {
    pub(crate) fn new(label: &str) -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let stamp = stamp.as_nanos();
        let name = format!("ads-memory-{label}-{}-{stamp}", std::process::id());
        let root = std::env::temp_dir().join(name);
        for name in ["", "first", "first/sub", "second", "second/sub"] {
            ControlDir::open_user_owned(&root.join(name), true).unwrap();
        }
        let links = Self {
            first: root.join("first").join("sub"),
            second: root.join("second").join("sub"),
            held: root.join("link").join("sub"),
            link: root.join("link"),
        };
        point(&links.link, links.first.parent().unwrap());
        links
    }

    pub(crate) fn hold(&self) -> ControlDir {
        ControlDir::open_user_owned(&self.held, false).unwrap()
    }

    pub(crate) fn change(&self) {
        point(&self.link, self.second.parent().unwrap());
    }
}

/// On Windows the link is a junction, which needs no privilege.
fn point(link: &Path, to: &Path) {
    #[cfg(unix)]
    {
        let _ = fs::remove_file(link);
        std::os::unix::fs::symlink(to, link).unwrap();
    }
    #[cfg(windows)]
    {
        let _ = fs::remove_dir(link);
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, to])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

pub(crate) fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}
