//! Unix removes by name, and another program may take the name after the file was checked.

use std::os::unix::fs::symlink;

use super::*;

const NAME: &str = "file";
const INSIDE: &str = "inside";

struct Folder(ControlDir);

impl Folder {
    fn new(label: &str) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let name = format!("ads-{label}-{}-{}", std::process::id(), now.as_nanos());
        let path = std::env::temp_dir().canonicalize().unwrap().join(name);
        Self(ControlDir::open_user_owned(&path, true).unwrap())
    }

    fn path(&self, name: &str) -> PathBuf {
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
