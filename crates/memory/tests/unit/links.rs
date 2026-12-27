//! Two private folders and a link in the way to one of them, for the tests of the held folder.

use crate::lock::BACKUP_LOCK;
use ads_private_dir::ControlDir;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) struct Links {
    /// Where `held` leads at first, and where it leads after `change`.
    pub(crate) first: PathBuf,
    pub(crate) second: PathBuf,
    /// A path to the first folder, through a link.
    pub(crate) held: PathBuf,
    link: PathBuf,
    root: PathBuf,
}

impl Links {
    pub(crate) fn new(label: &str) -> Self {
        let root = crate::folder::create(label);
        for name in ["first", "first/sub", "second", "second/sub"] {
            ControlDir::open_user_owned(&root.join(name), true).unwrap();
        }
        let links = Self {
            first: root.join("first").join("sub"),
            second: root.join("second").join("sub"),
            held: root.join("link").join("sub"),
            link: root.join("link"),
            root,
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

    /// Runs `replace` after the `call`th `real_path` from now, counted from 1.
    #[cfg(target_os = "linux")]
    pub(crate) fn replace_after(&self, call: u32) {
        let root = self.root.clone();
        after_real_path(call, Box::new(move || replace(&root)));
    }

    /// Where the first folder is after `replace_after` did it. The path `first` then leads to what
    /// was the second folder.
    #[cfg(target_os = "linux")]
    pub(crate) fn moved(&self) -> PathBuf {
        self.root.join("moved").join("sub")
    }
}

impl Drop for Links {
    /// Removes only the folder that `new` made for this value. What a link leads to stays.
    fn drop(&mut self) {
        let removed = fs::remove_dir_all(&self.root);
        if !std::thread::panicking() {
            removed.unwrap();
        }
    }
}

/// Moves the first folder away and puts the second in its place, without any link.
#[cfg(target_os = "linux")]
fn replace(root: &Path) {
    fs::rename(root.join("first"), root.join("moved")).unwrap();
    fs::rename(root.join("second"), root.join("first")).unwrap();
}

#[cfg(target_os = "linux")]
fn after_real_path(call: u32, run: Box<dyn FnOnce()>) {
    let hook: Box<dyn FnOnce()> = match call {
        1 => run,
        _ => Box::new(move || after_real_path(call - 1, run)),
    };
    ads_private_dir::AFTER_REAL_PATH.with(|next| *next.borrow_mut() = Some(hook));
}

/// The names in a folder and what each file holds.
#[cfg(target_os = "linux")]
pub(crate) fn contents(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let read = |name: String| {
        let bytes = fs::read(folder.join(&name)).unwrap();
        (name, bytes)
    };
    names(folder).into_iter().map(read).collect()
}

#[test]
fn the_folders_are_gone_after_the_links() {
    let links = Links::new("links");
    links.change();
    fs::write(links.first.join("file"), "text").unwrap();
    let root = links.root.clone();
    drop(links);
    assert!(!root.exists());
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

/// The names in a folder, without the lock of a backup.
pub(crate) fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.retain(|name| name != BACKUP_LOCK);
    names.sort();
    names
}

#[test]
fn links_with_the_same_label_get_different_folders() {
    let (first, second) = (Links::new("same-links"), Links::new("same-links"));
    assert_ne!(first.root, second.root);
}
