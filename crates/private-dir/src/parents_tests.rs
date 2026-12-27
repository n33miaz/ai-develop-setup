//! The folders above a private one, on Unix.

use std::os::unix::fs::{PermissionsExt, symlink};

use super::remove_tests::Folder;
use super::*;

/// A folder that holds `parent`, with this mode.
fn folder(label: &str, mode: u32) -> Folder {
    let folder = Folder::new(label);
    let parent = folder.path("parent");
    fs::create_dir(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(mode)).unwrap();
    folder
}

fn is_accepted(folder: &Folder, below: &str) -> bool {
    check_parents(&folder.path(below)).is_ok()
}

#[test]
fn a_parent_is_accepted_unless_others_may_write_to_it() {
    for (mode, accepted) in [
        (0o700, true),
        (0o755, true),
        (0o777, false),
        (0o757, false),
        (0o1777, true),
    ] {
        let folder = folder("parent", mode);
        fs::write(folder.path("parent/inside"), "synthetic").unwrap();
        assert_eq!(is_accepted(&folder, "parent/inside"), accepted, "{mode:o}");
        // What is there is not a folder, so nothing can be below it.
        assert!(!is_accepted(&folder, "parent/inside/file"), "{mode:o}");
        assert!(is_accepted(&folder, "parent"), "{mode:o}");
    }
}

#[test]
fn a_missing_folder_is_judged_by_the_nearest_one_that_exists() {
    for (mode, accepted) in [
        (0o700, true),
        (0o755, true),
        (0o777, false),
        (0o1777, false),
    ] {
        let folder = folder("missing", mode);
        for below in ["parent/product", "parent/data/product", "parent/a/b/c"] {
            assert_eq!(is_accepted(&folder, below), accepted, "{below} {mode:o}");
        }
        // The shared folder is not the nearest one here.
        assert!(is_accepted(&folder, "data/product"), "{mode:o}");
        assert!(!is_accepted(&folder, "missing/../parent/product"));
    }
}

#[test]
fn a_link_to_a_missing_folder_is_refused() {
    let folder = folder("dangling", 0o700);
    symlink("missing", folder.path("link")).unwrap();
    symlink("link", folder.path("again")).unwrap();
    symlink("parent", folder.path("good")).unwrap();
    symlink("good/missing", folder.path("through")).unwrap();
    for (link, accepted) in [
        ("link", false),
        ("again", false),
        ("through", false),
        ("good", true),
    ] {
        for below in ["product", "data/product"] {
            let path = format!("{link}/{below}");
            assert_eq!(is_accepted(&folder, &path), accepted, "{path}");
        }
    }
}

/// The bytes of an access list that also gives `extra` to the account with the number 12345.
#[cfg(target_os = "linux")]
fn access_list(extra: u16, mask: u16) -> Vec<u8> {
    const NO_ID: u32 = u32::MAX;
    let mut bytes = 2u32.to_le_bytes().to_vec();
    for (tag, allowed, id) in [
        (0x01u16, 7u16, NO_ID),
        (0x02, extra, 12345),
        (0x04, 0, NO_ID),
        (0x10, mask, NO_ID),
        (0x20, 0, NO_ID),
    ] {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(allowed.to_le_bytes());
        bytes.extend(id.to_le_bytes());
    }
    bytes
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_with_an_access_list_has_no_private_group() {
    use rustix::{fs::XattrFlags, io::Errno};
    let folder = folder("access-list", 0o770);
    let parent = folder.path("parent");
    let group = std::os::unix::fs::MetadataExt::gid(&fs::metadata(&parent).unwrap());
    let is_private = group.to_string() == Identity::current().unwrap().user;
    assert_eq!(is_accepted(&folder, "parent/product"), is_private);
    for (mask, accepted) in [(7, false), (5, true)] {
        let list = access_list(7, mask);
        let name = "system.posix_acl_access";
        match rustix::fs::setxattr(&parent, name, &list, XattrFlags::empty()) {
            Err(Errno::OPNOTSUPP) => {
                eprintln!("skipped: the file system of the test folder has no access lists");
                return;
            }
            set => set.unwrap(),
        }
        let mode = fs::metadata(&parent).unwrap().permissions().mode();
        assert_eq!(mode & 0o070, u32::from(mask) << 3);
        assert_eq!(is_accepted(&folder, "parent/product"), accepted, "{mask}");
    }
}

#[test]
fn a_parent_that_its_group_may_write_to_needs_the_private_group() {
    let user = Identity {
        user: "1000".into(),
        default_owner: "1000".into(),
    };
    let judge = |owner, group, mode, has_list, is_free| {
        unix_parent(&user, owner, group, mode, || has_list, is_free).is_ok()
    };
    for (owner, group, mode, accepted) in [
        (1000, 1000, 0o40770, true),
        (1000, 1000, 0o40772, false),
        (1000, 1001, 0o40770, false),
        (1000, 1001, 0o41770, true),
        (1000, 1001, 0o40750, true),
        (0, 0, 0o40755, true),
        (0, 0, 0o40775, false),
        (0, 0, 0o41777, true),
        (1001, 1000, 0o40700, false),
        (1001, 1001, 0o41777, false),
    ] {
        let found = judge(owner, group, mode, false, false);
        assert_eq!(found, accepted, "{owner}:{group} {mode:o}");
    }
    for (group, mode, has_list, is_free, accepted) in [
        (1000, 0o40770, true, false, false),
        (1000, 0o40750, true, false, true),
        (1000, 0o41770, true, false, true),
        (1000, 0o41770, false, true, true),
        (1000, 0o41770, true, true, false),
        (1001, 0o41770, false, true, false),
        (1000, 0o41777, false, true, false),
        (1001, 0o41755, false, true, true),
    ] {
        let found = judge(1000, group, mode, has_list, is_free);
        assert_eq!(found, accepted, "{group} {mode:o} {has_list} {is_free}");
    }
}

#[test]
fn a_link_above_is_checked_where_it_is_and_where_it_points() {
    let private = folder("link-private", 0o700);
    let open = folder("link-open", 0o777);
    for (index, (target, accepted)) in [
        (PathBuf::from("parent"), true),
        (PathBuf::from("./parent/../parent"), true),
        (private.path("parent"), true),
        (open.path("parent"), false),
        // The way there goes through the open folder.
        (open.path("parent/.."), false),
    ]
    .into_iter()
    .enumerate()
    {
        let link = format!("link-{index}");
        symlink(&target, private.path(&link)).unwrap();
        let below = format!("{link}/product");
        assert_eq!(is_accepted(&private, &below), accepted, "{target:?}");
    }
    // The link leads to a private folder, but others may write to the folder that holds it.
    symlink(private.path("parent"), open.path("parent/inside")).unwrap();
    assert!(!is_accepted(&open, "parent/inside/product"));
}

#[test]
fn a_path_without_an_end_or_a_root_is_refused() {
    let folder = folder("loop", 0o700);
    symlink("loop", folder.path("loop")).unwrap();
    assert!(!is_accepted(&folder, "loop/product"));
    assert!(check_parents(Path::new("parent/product")).is_err());
    assert!(check_parents(Path::new("/")).is_err());
}
