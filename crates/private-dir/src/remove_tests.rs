//! Unix removes by name, and another program may take the name after the file was checked.

use std::os::unix::fs::symlink;

use super::*;

const NAME: &str = "file";
const INSIDE: &str = "inside";

pub(super) struct Folder(ControlDir);

impl Folder {
    /// Skips the names that are taken.
    pub(super) fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap();
        let identity = Identity::current().unwrap();
        loop {
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("ads-{label}-{}-{next}", std::process::id()));
            match create_dir(&path, &identity) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                made => {
                    made.unwrap();
                    return Self(ControlDir::open_user_owned(&path, false).unwrap());
                }
            }
        }
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn names(&self) -> Vec<OsString> {
        let mut names = self.0.names().unwrap();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        for name in self.0.names().unwrap_or_default() {
            let path = self.0.path().join(name);
            if fs::remove_file(&path).is_err() {
                let _ = fs::remove_file(path.join(INSIDE));
                let _ = fs::remove_dir(&path);
            }
        }
        let _ = fs::remove_dir(self.0.path());
    }
}

type Remove = fn(&ControlDir, &File) -> io::Result<()>;

const REMOVALS: [(&str, Remove); 3] = [
    ("new", |dir, file| dir.remove_new_file(file, NAME)),
    ("by-id", |dir, file| {
        dir.remove_file(NAME, created_id(file)?).map(drop)
    }),
    ("signal", |dir, _| dir.signal(NAME, true).map(drop)),
];

/// Runs each removal while `replace` puts something else under the name after the check.
fn replaced_after_the_check(replace: fn(&Path), is_kept: fn(&Path) -> bool) {
    for (label, remove) in REMOVALS {
        let folder = Folder::new(label);
        let file = folder.0.create_new_file(NAME).unwrap();
        let (path, moved) = (folder.path(NAME), folder.path("moved"));
        let swap = move || {
            fs::rename(&path, moved).unwrap();
            replace(&path);
        };
        AFTER_CHECK.with(|hook| *hook.borrow_mut() = Some(Box::new(swap)));
        assert!(remove(&folder.0, &file).is_err(), "{label}");
        assert!(is_kept(&folder.path(NAME)), "{label}");
        assert_eq!(folder.names(), [NAME, "moved"], "{label}");
    }
}

#[test]
fn folders_with_the_same_label_are_different() {
    let (first, second) = (Folder::new("same"), Folder::new("same"));
    assert_ne!(first.0.path(), second.0.path());
}

#[test]
fn a_file_that_takes_the_name_after_the_check_is_kept() {
    replaced_after_the_check(
        |path| fs::write(path, "other").unwrap(),
        |path| fs::read_to_string(path).is_ok_and(|text| text == "other"),
    );
}

#[test]
fn a_link_that_takes_the_name_after_the_check_is_kept() {
    replaced_after_the_check(
        |path| symlink("moved", path).unwrap(),
        |path| fs::read_link(path).is_ok_and(|target| target == Path::new("moved")),
    );
}

#[test]
fn a_folder_that_takes_the_name_after_the_check_is_kept() {
    replaced_after_the_check(
        |path| {
            fs::create_dir(path).unwrap();
            fs::write(path.join(INSIDE), "").unwrap();
        },
        |path| path.join(INSIDE).exists(),
    );
}

/// The name may be taken once more before the other file is put back.
#[test]
fn a_file_that_cannot_be_put_back_is_kept_and_named() {
    let folder = Folder::new("put-back");
    fs::write(folder.path("aside"), "first").unwrap();
    fs::write(folder.path(NAME), "second").unwrap();
    let error = folder.0.put_back("aside", NAME, Kind::File).unwrap_err();
    let aside = folder.path("aside");
    assert!(error.to_string().contains(aside.to_str().unwrap()));
    assert_eq!(fs::read_to_string(aside).unwrap(), "first");
    assert_eq!(fs::read_to_string(folder.path(NAME)).unwrap(), "second");
}

#[test]
fn an_undisturbed_removal_leaves_nothing() {
    for (label, remove) in REMOVALS {
        let folder = Folder::new(label);
        let file = folder.0.create_new_file(NAME).unwrap();
        remove(&folder.0, &file).unwrap();
        assert!(folder.names().is_empty(), "{label}");
    }
}

/// A folder under the final name makes the rename fail.
fn failed_publish(folder: &Folder) {
    fs::create_dir(folder.path(NAME)).unwrap();
    assert!(folder.0.publish(NAME, b"data").is_err());
}

#[test]
fn a_failed_publish_leaves_no_temporary_file() {
    let folder = Folder::new("publish");
    failed_publish(&folder);
    assert_eq!(folder.names(), [NAME]);
}

#[test]
fn a_failed_publish_keeps_a_file_that_took_the_temporary_name() {
    let folder = Folder::new("publish-replaced");
    let path = folder.0.path().to_path_buf();
    let swap = move || {
        let mut entries = fs::read_dir(&path).unwrap().map(|entry| entry.unwrap());
        let temp = entries.find(|entry| entry.file_name() != NAME).unwrap();
        fs::rename(temp.path(), path.join("moved")).unwrap();
        fs::write(temp.path(), "other").unwrap();
    };
    BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(Box::new(swap)));
    failed_publish(&folder);
    let names = folder.names();
    assert_eq!(names.len(), 3, "{names:?}");
    let kept = fs::read_to_string(folder.0.path().join(&names[1])).unwrap();
    assert_eq!(kept, "other");
}

fn fail_the_rename(kind: io::ErrorKind) {
    RENAME_FAILURE.with(|failure| *failure.borrow_mut() = Some(kind.into()));
}

/// A rename may need room for the new name; a removal needs none.
#[test]
fn a_full_disk_does_not_stop_a_removal() {
    for kind in [io::ErrorKind::StorageFull, io::ErrorKind::QuotaExceeded] {
        for (label, remove) in REMOVALS {
            let folder = Folder::new(label);
            let file = folder.0.create_new_file(NAME).unwrap();
            fail_the_rename(kind);
            remove(&folder.0, &file).unwrap();
            assert!(folder.names().is_empty(), "{label} {kind}");
        }
    }
}

#[test]
fn a_full_disk_keeps_a_file_that_takes_the_name_after_the_check() {
    for (label, remove) in REMOVALS {
        let folder = Folder::new(label);
        let file = folder.0.create_new_file(NAME).unwrap();
        let (path, moved) = (folder.path(NAME), folder.path("moved"));
        let swap = move || {
            fs::rename(&path, moved).unwrap();
            fs::write(&path, "other").unwrap();
        };
        AFTER_CHECK.with(|hook| *hook.borrow_mut() = Some(Box::new(swap)));
        fail_the_rename(io::ErrorKind::StorageFull);
        assert!(remove(&folder.0, &file).is_err(), "{label}");
        let kept = fs::read_to_string(folder.path(NAME)).unwrap();
        assert_eq!(kept, "other", "{label}");
    }
}

fn fail_after_the_move() {
    let failure = io::ErrorKind::PermissionDenied.into();
    ASIDE_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
}

#[test]
fn a_removal_that_fails_after_the_move_names_what_it_left() {
    for (label, remove) in REMOVALS {
        let folder = Folder::new(label);
        let file = folder.0.create_new_file(NAME).unwrap();
        fail_after_the_move();
        let error = remove(&folder.0, &file).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{label}");
        let left = left_name(&error).expect(label).to_string();
        assert!(error.to_string().contains(&left), "{label}");
        assert_eq!(folder.names(), [left.as_str()], "{label}");
    }
}

/// Whether this process has the file at `path` open.
#[cfg(target_os = "linux")]
fn is_open(path: &Path) -> bool {
    let handles = fs::read_dir("/proc/self/fd").unwrap();
    let mut targets = handles.filter_map(|handle| fs::read_link(handle.ok()?.path()).ok());
    targets.any(|target| target == path)
}

/// An open file keeps its identity to itself, so the check cannot pass for a later file.
#[cfg(target_os = "linux")]
#[test]
fn a_file_is_held_open_from_its_check_to_its_removal() {
    let folder = Folder::new("held");
    let id = created_id(&folder.0.create_new_file(NAME).unwrap()).unwrap();
    let path = folder.path(NAME);
    let held = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = held.clone();
    let look = move || seen.set(is_open(&path));
    AFTER_CHECK.with(|hook| *hook.borrow_mut() = Some(Box::new(look)));
    assert!(folder.0.remove_file(NAME, id).unwrap());
    assert!(held.get());
}

#[test]
fn another_rename_failure_leaves_the_file() {
    for (label, remove) in REMOVALS {
        let folder = Folder::new(label);
        let file = folder.0.create_new_file(NAME).unwrap();
        fail_the_rename(io::ErrorKind::PermissionDenied);
        let error = remove(&folder.0, &file).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{label}");
        assert_eq!(folder.names(), [NAME], "{label}");
    }
}

/// Removing asks for rights on the folder, not for reading the file. The user of the test must not
/// be root, which reads everything.
#[cfg(target_os = "linux")]
#[test]
fn a_file_without_read_permission_is_removed() {
    use std::os::unix::fs::PermissionsExt;
    PIN_BY_OPENING.set(true);
    for mode in [0o200, 0o000] {
        let folder = Folder::new(&format!("unreadable-{mode}"));
        let file = folder.0.create_new_file(NAME).unwrap();
        let id = created_id(&file).unwrap();
        file.set_permissions(fs::Permissions::from_mode(mode))
            .unwrap();
        assert!(File::open(folder.path(NAME)).is_err(), "run as a user");
        let (info, held) = folder.0.hold_entry(NAME).unwrap();
        assert_eq!((info.id, held.is_some()), (id, mode == 0o200), "{mode:o}");
        assert!(folder.0.remove_file(NAME, id).unwrap(), "{mode:o}");
        assert!(folder.names().is_empty(), "{mode:o}");
    }
}
