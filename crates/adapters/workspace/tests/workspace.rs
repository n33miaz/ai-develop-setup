use std::{
    fs,
    io::ErrorKind,
    path::PathBuf,
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use ads_adapter_workspace::Workspace;
use ads_core::graph::scan::{ListedKind, Tree};

/// A new folder under the build's temporary folder; left for the next clean.
fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).expect("temporary folder");
    loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = root.join(format!("{name}-{}-{next}", process::id()));
        match fs::create_dir(&folder) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|()| folder).expect("scratch"),
        }
    }
}

fn link_folder(target: &PathBuf, link: &PathBuf) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).expect("symlink");
    #[cfg(windows)]
    {
        let status = process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, target])
            .stdout(process::Stdio::null())
            .status()
            .expect("mklink");
        assert!(status.success());
    }
}

#[test]
fn folders_with_the_same_name_are_different() {
    assert_ne!(scratch("same"), scratch("same"));
}

#[test]
fn lists_and_reads_with_metadata() {
    let root = scratch("reads");
    fs::create_dir(root.join("docs")).expect("folder");
    fs::write(root.join("docs/a.md"), "hello").expect("file");
    let workspace = Workspace::new(root);
    let listed = workspace.list("docs", 10).expect("listed").entries;
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].name.as_str(), listed[0].kind, listed[0].size),
        ("a.md", ListedKind::File, Some(5))
    );
    assert!(listed[0].date.is_some());
    assert_eq!(workspace.read("docs/a.md", 5).as_deref(), Some("hello"));
    assert_eq!(workspace.read("docs/a.md", 4), None);
    assert_eq!(workspace.read("docs/../docs/a.md", 5), None);
}

#[test]
fn never_goes_through_a_link() {
    let outside = scratch("outside");
    fs::write(outside.join("far.md"), "far").expect("file");
    let root = scratch("linked");
    link_folder(&outside, &root.join("way"));
    let workspace = Workspace::new(root);
    assert!(workspace.list("", 10).expect("root").entries.is_empty());
    assert!(workspace.list("way", 10).is_none());
    assert_eq!(workspace.read("way/far.md", 100), None);
}

#[test]
fn reports_a_link_by_name_only() {
    let outside = scratch("pointed");
    fs::write(outside.join("far.md"), "far").expect("file");
    let root = scratch("named");
    fs::write(root.join("a.md"), "").expect("file");
    link_folder(&outside, &root.join("auth.json"));
    let workspace = Workspace::new(root);
    let listing = workspace.list("", 10).expect("root");
    assert_eq!(listing.left_out, ["auth.json"]);
    assert_eq!((listing.entries.len(), listing.examined), (1, 2));
    assert_eq!((listing.unreadable, listing.more), (0, false));
    assert!(workspace.list("auth.json", 10).is_none());
    assert_eq!(workspace.read("auth.json/far.md", 100), None);
}

#[test]
fn never_starts_from_a_root_that_is_a_link() {
    let outside = scratch("target");
    fs::write(outside.join("far.md"), "far").expect("file");
    let way = scratch("root").join("way");
    link_folder(&outside, &way);
    // A trailing separator would make the system follow the link.
    for root in [way.clone(), way.join("")] {
        let workspace = Workspace::new(root);
        assert!(workspace.list("", 10).is_none());
        assert_eq!(workspace.read("far.md", 100), None);
    }
    assert!(Workspace::new(outside.clone()).list("", 10).is_some());
    let file = Workspace::new(outside.join("far.md"));
    assert!(file.list("", 10).is_none());
}

#[test]
fn a_wide_root_is_listed_only_up_to_the_limit() {
    let root = scratch("wide");
    for number in 0..50 {
        fs::write(root.join(format!("{number}.md")), "").expect("file");
    }
    let workspace = Workspace::new(root);
    for (limit, more) in [(3, true), (50, false), (51, false)] {
        let listing = workspace.list("", limit).expect("root");
        assert_eq!(listing.entries.len(), limit.min(50));
        assert_eq!((listing.examined, listing.more), (limit.min(50), more));
    }
}

/// Only Linux takes a name that is not UTF-8 on every file system.
#[cfg(target_os = "linux")]
#[test]
fn counts_unreadable_entries_but_not_links() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let root = scratch("unreadable");
    fs::write(root.join(OsStr::from_bytes(b"\xff.md")), "").expect("file");
    fs::write(root.join("a.md"), "").expect("file");
    for way in [OsStr::new("way"), OsStr::from_bytes(b"\xffway")] {
        link_folder(&scratch("elsewhere"), &root.join(way));
    }
    let listing = Workspace::new(root).list("", 10).expect("root");
    assert_eq!((listing.entries.len(), listing.unreadable), (1, 1));
    assert_eq!(listing.examined, 4);
    assert_eq!(listing.left_out, ["way"]);
}
