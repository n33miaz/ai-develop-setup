//! A private folder that leaves the disk with the files of its test.

use ads_private_dir::{ControlDir, FixtureDir, Identity};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// The path of a new private folder, which the test removes.
pub(crate) fn create(label: &str) -> PathBuf {
    allocate(label, &NEXT, create_named)
}

/// Skips the names that are taken.
fn allocate<T>(label: &str, next: &AtomicU64, make: fn(String) -> io::Result<T>) -> T {
    let process = std::process::id();
    loop {
        let number = next.fetch_add(1, Ordering::Relaxed);
        match make(format!("ads-memory-{label}-{process}-{number}")) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return made.unwrap(),
        }
    }
}

fn create_named(name: String) -> io::Result<PathBuf> {
    let path = std::env::temp_dir().join(name);
    ads_private_dir::create_dir(&path, &Identity::current()?)?;
    Ok(path)
}

pub(crate) struct Folder {
    /// `None` once the cleanup starts: on Windows this handle keeps the folder from being removed.
    held: Option<ControlDir>,
    /// The same folder, to tell it from another one that has its name by then.
    made: FixtureDir,
    parent: FixtureDir,
    name: String,
}

impl Folder {
    pub(crate) fn new(label: &str) -> Self {
        allocate(label, &NEXT, Self::make)
    }

    /// A folder that already has the name is an error and stays as it is.
    fn make(name: String) -> io::Result<Self> {
        let path = create_named(name.clone())?;
        Ok(Self {
            held: Some(ControlDir::open_user_owned(&path, false)?),
            made: FixtureDir::open(&path)?,
            parent: FixtureDir::open(&std::env::temp_dir().canonicalize()?)?,
            name,
        })
    }

    fn clean(&mut self) -> io::Result<()> {
        self.held = None;
        let found = self.parent.child(&self.name)?;
        if !found.same_directory(&self.made)? {
            return Err(io::Error::other("another folder has the name"));
        }
        for file in FILES {
            match found.remove_file(file) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        found.remove()
    }
}

impl std::ops::Deref for Folder {
    type Target = ControlDir;

    fn deref(&self) -> &ControlDir {
        self.held.as_ref().expect("held until the end of the test")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let cleaned = self.clean();
        if !std::thread::panicking() {
            cleaned.unwrap();
        }
    }
}

const FILES: [&str; 3] = ["memory.db", "memory.db-wal", "memory.db-shm"];

/// Each file holds its own name.
fn fill(folder: &Folder) {
    for file in FILES {
        let mut opened = folder.lock_file(file).unwrap();
        opened.write_all(file.as_bytes()).unwrap();
    }
}

fn contents(path: &Path) -> [Option<String>; 3] {
    FILES.map(|file| std::fs::read_to_string(path.join(file)).ok())
}

#[test]
fn a_folder_that_already_exists_is_an_error_and_keeps_its_files() {
    let folder = Folder::new("taken");
    fill(&folder);

    let error = Folder::make(folder.name.clone()).map(drop).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    assert_eq!(
        contents(folder.path()),
        FILES.map(|file| Some(file.to_owned()))
    );
}

#[test]
fn folders_with_the_same_label_and_number_get_different_names() {
    let first = allocate("same", &AtomicU64::new(0), Folder::make);
    fill(&first);

    let second = allocate("same", &AtomicU64::new(0), Folder::make);

    assert_ne!(first.name, second.name);
    assert_eq!(
        contents(first.path()),
        FILES.map(|file| Some(file.to_owned()))
    );
}

#[test]
fn the_cleanup_leaves_another_folder_with_the_same_name() {
    let mut folder = Folder::new("replaced");
    let path = folder.path().to_path_buf();
    let moved = format!("{}-moved", folder.name);
    folder.held = None;
    std::fs::rename(&path, path.with_file_name(&moved)).unwrap();
    let mut other = Folder::make(folder.name.clone()).unwrap();
    fill(&other);
    // On Windows this handle alone would keep the cleanup out.
    other.held = None;

    let cleaned = folder.clean();
    // Each folder is removed by its own cleanup, under the name it has now.
    folder.name = moved;

    assert_eq!(
        cleaned.unwrap_err().to_string(),
        "another folder has the name"
    );
    assert_eq!(contents(&path), FILES.map(|file| Some(file.to_owned())));
}

#[test]
fn the_folder_is_gone_after_its_test() {
    let folder = Folder::new("gone");
    let path = folder.path().to_path_buf();
    drop(folder.lock_file("memory.db").unwrap());
    drop(folder);
    assert!(!path.exists());
}
