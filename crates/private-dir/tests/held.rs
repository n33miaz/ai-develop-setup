//! What another process holds for a moment gets one answer, whatever code the system gave.

use ads_private_dir::{ControlDir, Identity, create_dir, created_id, is_held, lacks_hard_links};
use std::fs;
use std::io::{Error, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// The path of a new folder of one test; the names that are taken are skipped.
fn folder(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let identity = Identity::current().unwrap();
    loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("{label}-{}-{next}", std::process::id()));
        match create_dir(&path, &identity) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|()| path).unwrap(),
        }
    }
}

#[test]
fn folders_with_the_same_label_are_different() {
    assert_ne!(folder("same"), folder("same"));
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

#[test]
fn only_a_disk_without_hard_links_is_reported_as_one() {
    let code = |code| lacks_hard_links(&Error::from_raw_os_error(code));
    assert!(code(1) && lacks_hard_links(&ErrorKind::Unsupported.into()));
    // Missing, denied and a full disk.
    assert!(!code(2) && !code(5) && !code(13) && !code(28));
    assert!(!lacks_hard_links(&ErrorKind::PermissionDenied.into()));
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
    folder.remove_new_file(&file, "free").unwrap();
    drop(file);
    assert!(!folder.has_entry("free").unwrap());
}

#[test]
fn an_existing_file_is_looked_at_opened_and_removed_by_its_name() {
    let folder = ControlDir::open_user_owned(&folder("existing"), true).unwrap();
    assert!(!folder.has_private_file("file").unwrap());
    assert!(!folder.remove_file("file", [0; 3]).unwrap());
    let missing = folder.entry_info("file").unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::NotFound);

    let created = created_id(&folder.create_new_file("file").unwrap()).unwrap();
    let path = folder.path().join("file");
    fs::write(&path, "text").unwrap();
    assert!(folder.has_private_file("file").unwrap());
    let (info, meta) = (folder.entry_info("file").unwrap(), path.metadata().unwrap());
    assert!(info.plain && info.id == created);
    assert_eq!((info.len, info.modified), (4, meta.modified().unwrap()));
    let mut text = String::new();
    let mut shared = folder.open_shared_file("file").unwrap();
    std::io::Read::read_to_string(&mut shared, &mut text).unwrap();
    assert_eq!(text, "text");
    drop(shared);

    let again = folder.reopen_new_file("file").unwrap();
    folder.name_new_file(&again, "file", "named").unwrap();
    drop(again);
    assert_eq!(folder.entry_info("named").unwrap().id, info.id);
    // Only Unix, which links, keeps the first name.
    assert_eq!(folder.remove_file("file", info.id).unwrap(), cfg!(unix));
    assert_eq!(folder.names().unwrap(), ["named"]);
    // Another file is not removed.
    assert!(folder.remove_file("named", [0; 3]).is_err());
    assert!(folder.remove_file("named", info.id).unwrap());
    assert!(folder.names().unwrap().is_empty());

    // A folder is not a file.
    fs::create_dir(&path).unwrap();
    let info = folder.entry_info("file").unwrap();
    assert!(!info.plain);
    assert!(folder.has_private_file("file").is_err());
    assert!(folder.remove_file("file", info.id).is_err() && path.exists());
}

/// Every path below `root`, with the size of the files.
fn tree(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let metadata = entry.metadata().unwrap();
        if metadata.is_dir() {
            found.push((entry.path(), 0));
            found.extend(tree(&entry.path()));
        } else {
            found.push((entry.path(), metadata.len()));
        }
    }
    found.sort();
    found
}

#[test]
fn every_operation_takes_only_a_plain_name() {
    let root = folder("plain-names");
    let outside = ControlDir::open_user_owned(&root, true).unwrap();
    let held = ControlDir::open_user_owned(&root.join("held"), true).unwrap();
    ControlDir::open_user_owned(&root.join("held/a"), true).unwrap();
    drop(outside.create_new_file("x").unwrap());
    let part = held.create_new_file("part").unwrap();

    type Operation<'a> = &'a dyn Fn(&str) -> std::io::Result<()>;
    let now = SystemTime::now();
    let operations: &[(&str, Operation)] = &[
        ("open_private_file", &|name| {
            held.open_private_file(name).map(drop)
        }),
        ("open_shared_file", &|name| {
            held.open_shared_file(name).map(drop)
        }),
        ("reopen_new_file", &|name| {
            held.reopen_new_file(name).map(drop)
        }),
        ("has_private_file", &|name| {
            held.has_private_file(name).map(drop)
        }),
        ("entry_info", &|name| held.entry_info(name).map(drop)),
        ("remove_file", &|name| {
            held.remove_file(name, [0; 3]).map(drop)
        }),
        ("lock_file", &|name| held.lock_file(name).map(drop)),
        ("has_entry", &|name| held.has_entry(name).map(drop)),
        ("create_new_file", &|name| {
            held.create_new_file(name).map(drop)
        }),
        ("name_new_file from", &|name| {
            held.name_new_file(&part, name, "final")
        }),
        ("name_new_file to", &|name| {
            held.name_new_file(&part, "part", name)
        }),
        ("remove_new_file", &|name| held.remove_new_file(&part, name)),
        ("publish", &|name| held.publish(name, b"new")),
        ("signal", &|name| held.signal(name, true).map(drop)),
        ("dated_signal", &|name| {
            held.dated_signal(name, now, false).map(drop)
        }),
        #[cfg(windows)]
        ("check_user_owned_file_if_present", &|name| {
            held.check_user_owned_file_if_present(name)
        }),
        #[cfg(windows)]
        ("try_publish_with_temp name", &|name| {
            held.try_publish_with_temp(name, "temp", b"new", fs::File::sync_all)
                .map(drop)
        }),
        #[cfg(windows)]
        ("try_publish_with_temp temp", &|name| {
            held.try_publish_with_temp("final", name, b"new", fs::File::sync_all)
                .map(drop)
        }),
    ];
    let absolute = ["x", "new"].map(|name| root.join(name).to_str().unwrap().to_owned());
    let names = ["../x", "../new", "a/b", "", ".", ".."];
    let names = names.into_iter().chain(absolute.iter().map(String::as_str));

    let mut wrong = Vec::new();
    for name in names {
        for (operation, run) in operations {
            let before = tree(&root);
            // Another error is of the system, which was given the name.
            let refused = run(name).is_err_and(|error| error.to_string().contains("file name"));
            if !refused || tree(&root) != before {
                wrong.push((operation, name));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Without search permission the folder tells nothing about its entries.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_searched_does_not_say_an_entry_exists() {
    use std::os::unix::fs::PermissionsExt;
    if ads_private_dir::Identity::current().unwrap().user == "0" {
        return; // The permission does not bind this user.
    }
    let folder = ControlDir::open_user_owned(&folder("no-search"), true).unwrap();
    drop(folder.create_new_file("taken").unwrap());
    let set_mode = |mode| fs::set_permissions(folder.path(), fs::Permissions::from_mode(mode));
    set_mode(0o600).unwrap();
    let answers = ["taken", "free"].map(|name| folder.has_entry(name));
    set_mode(0o700).unwrap();
    for answer in answers {
        assert_eq!(answer.unwrap_err().kind(), ErrorKind::PermissionDenied);
    }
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
    use ads_private_dir::{ControlDir, check_child_name};
    use std::fs::{self, File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;
    use std::process::Command;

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

    /// A junction at `link` to the folder `target`; it needs no privilege.
    fn junction(link: &Path, target: &Path) {
        // `mklink` reads `/` as an option: hand it backslashes only.
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(native(link))
            .arg(native(target))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    #[test]
    fn a_junction_that_changes_does_not_move_the_real_path() {
        let root = folder("real-junction");
        for name in ["", "first", "first/sub", "second", "second/sub"] {
            ControlDir::open_user_owned(&root.join(name), true).unwrap();
        }
        let (link, sub) = (root.join("link"), root.join("first/sub"));
        junction(&link, &root.join("first"));
        let held = ControlDir::open_user_owned(&link.join("sub"), false).unwrap();
        assert_eq!(held.real_path().unwrap(), sub.canonicalize().unwrap());

        // This removes the junction, not the folder it leads to.
        fs::remove_dir(&link).unwrap();
        assert!(held.real_path().is_err(), "the path leads nowhere");
        junction(&link, &root.join("second"));
        let error = held.real_path().unwrap_err();
        assert!(error.to_string().contains("another folder"), "{error}");

        fs::remove_dir(&link).unwrap();
        junction(&link, &root.join("first"));
        assert_eq!(held.real_path().unwrap(), sub.canonicalize().unwrap());
    }

    /// Names that ordinary programs do not open, or that they take for another file.
    const REFUSED: &[&str] = &[
        "",
        ".",
        "..",
        "a/b",
        "a\\b",
        "a:b",
        "a\0b",
        "out.",
        "out ",
        "out. .",
        "nul",
        "NUL",
        "Con",
        "prn.txt",
        "aux.tar.gz",
        "nul .txt",
        "com1",
        "COM9.jsonl",
        "lpt1",
        "LPT9.x",
        "com\u{b9}",
        "CONIN$",
        "conout$",
    ];

    const ACCEPTED: &[&str] = &[
        "out.jsonl",
        ".hidden",
        "a b",
        "a..b",
        "null",
        "nul-1",
        "console",
        "com",
        "com0",
        "com10",
        "lpt",
        "x.nul",
    ];

    #[test]
    fn every_entry_takes_only_a_name_that_ordinary_programs_can_open() {
        let folder = ControlDir::open_user_owned(&folder("names"), true).unwrap();
        type Entry = fn(&ControlDir, &str) -> std::io::Result<()>;
        // In this order an accepted name is created, looked at and, by the signal, removed.
        let entries: [(&str, Entry); 6] = [
            ("check", |_, name| check_child_name(name)),
            ("lock", |dir, name| dir.lock_file(name).map(drop)),
            ("open", |dir, name| dir.open_private_file(name).map(drop)),
            ("owned", ControlDir::check_user_owned_file_if_present),
            ("exists", |dir, name| dir.has_entry(name).map(drop)),
            ("signal", |dir, name| dir.signal(name, true).map(drop)),
        ];
        for name in ACCEPTED {
            for (entry, run) in entries {
                run(&folder, name).unwrap_or_else(|error| panic!("{entry} {name:?}: {error}"));
            }
            assert!(!folder.has_entry(name).unwrap(), "{name:?}");
        }
        let mut accepted = Vec::new();
        for name in REFUSED {
            for (entry, run) in entries {
                // Another error is of the system, which was given the name.
                let refused = run(&folder, name).err();
                if !refused.is_some_and(|error| error.to_string().contains("file name")) {
                    accepted.push((entry, name));
                }
            }
        }
        assert!(accepted.is_empty(), "{accepted:?}");
    }
}
