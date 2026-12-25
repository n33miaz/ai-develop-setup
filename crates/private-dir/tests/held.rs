//! What another process holds for a moment gets one answer, whatever code the system gave.

use ads_private_dir::{ControlDir, is_held};
use std::fs;
use std::io::{Error, ErrorKind, Write};
use std::path::PathBuf;

/// The path of a new folder of one test.
fn folder(label: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    root.join(format!("{label}-{}-{stamp}", std::process::id()))
}

#[test]
fn only_the_codes_of_a_held_file_are_held() {
    // Sharing violation, lock violation and pending deletion.
    for code in [32, 33, 303] {
        let held = is_held(&Error::from_raw_os_error(code));
        assert_eq!(held, cfg!(windows), "{code}");
    }
    // Missing, denied and a failed device.
    for code in [2, 5, 1117] {
        assert!(!is_held(&Error::from_raw_os_error(code)), "{code}");
    }
    assert!(!is_held(&Error::other("text")));
    assert!(!is_held(&ErrorKind::PermissionDenied.into()));
}

#[cfg(unix)]
#[test]
fn the_real_path_is_of_the_folder_that_is_held() {
    use std::os::unix::fs::symlink;
    let root = folder("real");
    for name in ["", "first", "first/sub", "second", "second/sub"] {
        ControlDir::open_user_owned(&root.join(name), true).unwrap();
    }
    let (link, sub) = (root.join("link"), root.join("first/sub"));
    symlink(root.join("first"), &link).unwrap();
    let held = ControlDir::open_user_owned(&link.join("sub"), false).unwrap();
    assert_eq!(held.real_path().unwrap(), sub.canonicalize().unwrap());

    fs::remove_file(&link).unwrap();
    symlink(root.join("second"), &link).unwrap();
    match held.real_path() {
        Ok(real) => assert_eq!(real, sub.canonicalize().unwrap()),
        Err(error) if cfg!(target_os = "linux") => panic!("{error}"),
        // Elsewhere the system is not asked where the folder is, and the changed path is refused.
        Err(_) => {}
    }
    fs::remove_dir(&sub).unwrap();
    assert!(held.real_path().is_err(), "the folder is gone");
}

#[test]
fn a_new_file_never_takes_the_name_of_another() {
    let folder = ControlDir::open_user_owned(&folder("new-file"), true).unwrap();
    let read = |name| fs::read_to_string(folder.path().join(name)).unwrap();
    let mut file = folder.create_new_file("part").unwrap();
    file.write_all(b"new").unwrap();
    let again = folder.create_new_file("part").unwrap_err();
    assert_eq!(again.kind(), ErrorKind::AlreadyExists);
    fs::write(folder.path().join("taken"), "old").unwrap();
    assert!(folder.has_entry("taken").unwrap() && !folder.has_entry("free").unwrap());

    let taken = folder.name_new_file(&file, "part", "taken").unwrap_err();
    assert_eq!(taken.kind(), ErrorKind::AlreadyExists);
    assert_eq!(read("taken"), "old");
    folder.name_new_file(&file, "part", "free").unwrap();
    assert_eq!(read("free"), "new");
    // Only Unix, which links, keeps the first name.
    assert_eq!(folder.has_entry("part").unwrap(), cfg!(unix));
    for name in ["", ".", "..", "a/b"] {
        assert!(folder.create_new_file(name).is_err(), "{name:?}");
        assert!(
            folder.name_new_file(&file, "part", name).is_err(),
            "{name:?}"
        );
    }
    folder.remove_new_file(&file, "free").unwrap();
    drop(file);
    assert!(!folder.has_entry("free").unwrap());
}

/// Unix has to go by the name, and the name may be of another file by now.
#[cfg(unix)]
#[test]
fn a_file_that_replaced_the_new_one_is_left_alone() {
    let folder = ControlDir::open_user_owned(&folder("replaced"), true).unwrap();
    let file = folder.create_new_file("part").unwrap();
    let path = folder.path().join("part");
    fs::remove_file(&path).unwrap();
    fs::write(&path, "other").unwrap();
    assert!(folder.name_new_file(&file, "part", "final").is_err());
    assert!(folder.remove_new_file(&file, "part").is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "other");
    assert!(!folder.has_entry("final").unwrap());
}

#[cfg(windows)]
mod windows {
    use super::{folder, is_held};
    use ads_private_dir::ControlDir;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;

    const DELETE: u32 = 0x0001_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;

    #[test]
    fn a_folder_held_with_delete_access_is_held() {
        let path = folder("held-folder");
        drop(ControlDir::open_user_owned(&path, true).unwrap());
        let mut options = OpenOptions::new();
        options.access_mode(DELETE).custom_flags(BACKUP_SEMANTICS);
        let holder = options.open(&path).unwrap();

        let error = ControlDir::open_user_owned(&path, true).err().unwrap();

        assert!(is_held(&error), "{error:?}");
        drop(holder);
        ControlDir::open_user_owned(&path, false).unwrap();
    }

    #[test]
    fn a_file_held_with_delete_access_is_held() {
        let folder = ControlDir::open_user_owned(&folder("held-file"), true).unwrap();
        drop(folder.lock_file("listed").unwrap());
        let mut options = OpenOptions::new();
        options.access_mode(DELETE);
        let holder = options.open(folder.path().join("listed")).unwrap();

        // This open does not let others delete the file, which the holder already may.
        let error = folder.open_private_file("listed").unwrap_err();

        assert!(is_held(&error), "{error:?}");
        drop(holder);
        folder.open_private_file("listed").unwrap();
    }

    #[test]
    fn a_file_with_a_pending_deletion_is_held() {
        let folder = ControlDir::open_user_owned(&folder("pending"), true).unwrap();
        drop(folder.lock_file("listed").unwrap());
        let path = folder.path().join("listed");
        let last = File::open(&path).unwrap();
        let mut options = OpenOptions::new();
        options.access_mode(DELETE).custom_flags(DELETE_ON_CLOSE);
        // The file goes away only when `last`, the last handle to it, is closed.
        drop(options.open(&path).unwrap());

        for error in [
            folder.check_user_owned_file_if_present("listed").err(),
            folder.open_private_file("listed").err(),
            folder.lock_file("listed").err(),
        ] {
            let error = error.expect("the name is still taken");
            assert!(is_held(&error), "{error:?}");
        }
        drop(last);
        folder.check_user_owned_file_if_present("listed").unwrap();
        folder.lock_file("listed").unwrap();
    }
}
