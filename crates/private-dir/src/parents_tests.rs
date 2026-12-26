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
        assert_eq!(is_accepted(&folder, "parent/product"), accepted, "{mode:o}");
        let deeper = is_accepted(&folder, "parent/product/file");
        // `product` does not exist, so there is nothing to accept below it.
        assert!(!deeper, "{mode:o}");
        assert!(is_accepted(&folder, "parent"), "{mode:o}");
    }
}

#[test]
fn a_parent_that_its_group_may_write_to_needs_the_private_group() {
    let user = Identity {
        user: "1000".into(),
        default_owner: "1000".into(),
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
        let found = unix_parent(&user, owner, group, mode).is_ok();
        assert_eq!(found, accepted, "{owner}:{group} {mode:o}");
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
