use super::*;
use crate::supervisor::tests::{TestDir, folder_link};

fn layout() -> Layout {
    Layout::load().unwrap()
}

/// A fresh base folder whose path has no `..` component, which a product root requires.
fn base() -> PathBuf {
    let dir = TestDir::new();
    let mut clean = PathBuf::new();
    for component in dir.0.components() {
        match component {
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other),
        }
    }
    clean
}

fn root_in(base: &Path) -> ProductRoot {
    layout().root_in(base, &[]).unwrap()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn defaults_are_valid() {
    layout();
}

#[test]
fn install_then_uninstall_leaves_nothing_and_keeps_neighbors() {
    let base = base();
    let neighbor = base.join("neighbor.txt");
    let neighbor_in_dir = base.join("other-app").join("data.txt");
    write(&neighbor, "keep");
    write(&neighbor_in_dir, "keep");
    let root = root_in(&base);

    root.install_version("0.1.0-dev.1", |dir| {
        write(&dir.join("ads-launcher.exe"), "bin");
        write(&dir.join("assets").join("deep").join("a.txt"), "a");
        Ok(())
    })
    .unwrap();
    assert_eq!(
        root.current_version().unwrap().as_deref(),
        Some("0.1.0-dev.1")
    );

    let plan = root.plan_uninstall().unwrap();
    assert!(plan.entries().all(|p| p.starts_with(root.path())));
    assert!(root.path().exists(), "the dry run must remove nothing");
    root.uninstall(&plan).unwrap();

    assert!(!root.path().exists());
    assert_eq!(fs::read_to_string(&neighbor).unwrap(), "keep");
    assert_eq!(fs::read_to_string(&neighbor_in_dir).unwrap(), "keep");
}

#[test]
fn current_pointer_switches_between_versions_and_keeps_the_old_folder() {
    let root = root_in(&base());
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    root.install_version("1.1.0", |dir| fs::write(dir.join("f"), "2"))
        .unwrap();
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.1.0"));
    assert!(root.path().join("versions/1.0.0/f").is_file());
    assert!(root.install_version("1.1.0", |_| Ok(())).is_err());
}

#[test]
fn failed_install_keeps_the_previous_version_current_and_no_partial_folder() {
    let root = root_in(&base());
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let result = root.install_version("2.0.0", |dir| {
        fs::write(dir.join("half"), "x")?;
        Err(io::Error::other("interrupted"))
    });
    assert!(result.is_err());
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    assert!(!root.path().join("versions/2.0.0").exists());
    assert!(!root.path().join("versions/.2.0.0.partial").exists());
}

#[test]
fn failed_staging_cleanup_preserves_the_pointer_and_population_error() {
    let mut layout = layout();
    layout.uninstall_max_depth = 1;
    let root = layout.root_in(&base(), &[]).unwrap();
    root.install_version("1.0.0", |_| Ok(())).unwrap();
    let error = root
        .install_version("2.0.0", |dir| {
            fs::create_dir_all(dir.join("one/two"))?;
            Err(io::Error::other("population failed"))
        })
        .unwrap_err();

    assert_eq!(error.to_string(), "population failed");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    let leftover = root.path().join("versions/.2.0.0.partial/one/two");
    assert!(leftover.is_dir());
    fs::remove_dir(leftover).unwrap();
    root.install_version("2.0.0", |_| Ok(())).unwrap();
    assert_eq!(root.current_version().unwrap().as_deref(), Some("2.0.0"));
    assert!(!root.path().join("versions/2.0.0/one").exists());
}

#[test]
fn a_version_named_like_staging_survives_installing_its_base_name() {
    let root = root_in(&base());
    root.install_version("1.0.0.partial", |dir| fs::write(dir.join("f"), "kept"))
        .unwrap();
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "new"))
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("versions/1.0.0.partial/f")).unwrap(),
        "kept"
    );
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));

    root.install_version("2.0.0.partial", |dir| fs::write(dir.join("f"), "kept"))
        .unwrap();
    let failed = root.install_version("2.0.0", |_| Err(io::Error::other("interrupted")));
    assert!(failed.is_err());
    assert_eq!(
        fs::read_to_string(root.path().join("versions/2.0.0.partial/f")).unwrap(),
        "kept"
    );
}

#[test]
fn rejects_unsafe_version_names() {
    let root = root_in(&base());
    for bad in ["", "..", "../x", "a/b", "a\\b", ".hidden", "x.", "a b"] {
        assert!(root.install_version(bad, |_| Ok(())).is_err(), "{bad:?}");
    }
}

#[test]
fn uninstall_leaves_a_root_that_holds_a_foreign_file() {
    let root = root_in(&base());
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    write(&root.path().join("notes.txt"), "user file");
    let plan = root.plan_uninstall().unwrap();
    root.uninstall(&plan).unwrap();
    assert!(root.path().join("notes.txt").is_file());
    assert!(!root.path().join("versions").exists());
}

#[test]
fn uninstall_with_an_invalid_root_is_refused() {
    let base = base();
    let layout = layout();
    let name = layout.product_dir_name.clone();
    let profile = base.join("profile");
    let protected = [profile.clone()];
    let drive_root = base.ancestors().last().unwrap().to_path_buf();

    let cases: Vec<(&str, PathBuf)> = vec![
        ("empty", PathBuf::new()),
        ("relative", PathBuf::from(&name)),
        ("drive root", drive_root.clone()),
        ("drive root plus name", drive_root.join(&name)),
        ("user profile", profile.clone()),
        ("wrong name", base.join("Documents")),
        ("parent traversal", base.join("x").join("..").join(&name)),
    ];
    for (label, path) in cases {
        assert!(layout.root(&path, &protected).is_err(), "{label}");
    }
    // A product root that contains a protected folder is refused even with the right name.
    let outer = base.join(&name);
    assert!(layout.root(&outer, &[outer.join("home")]).is_err());
    assert!(layout.root(&outer, std::slice::from_ref(&outer)).is_err());
    // A product folder inside the profile is still a valid product root.
    assert!(layout.root(&profile.join(&name), &protected).is_ok());
}

#[test]
fn refused_root_removes_nothing() {
    let base = base();
    let victim = base.join("Documents");
    write(&victim.join("report.txt"), "mine");
    assert!(layout().root(&victim, &[]).is_err());
    assert!(victim.join("report.txt").is_file());
}

#[test]
fn plan_from_another_root_is_refused() {
    let base = base();
    let a = layout()
        .root(&base.join("a").join("ai-develop-setup"), &[])
        .unwrap();
    let b = layout()
        .root(&base.join("b").join("ai-develop-setup"), &[])
        .unwrap();
    a.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    b.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let plan = a.plan_uninstall().unwrap();
    assert!(b.uninstall(&plan).is_err());
    assert!(b.path().join("versions/1.0.0/f").is_file());
}

#[test]
fn too_deep_tree_is_refused_before_anything_is_removed() {
    let mut layout = layout();
    layout.uninstall_max_depth = 2;
    let root = layout.root_in(&base(), &[]).unwrap();
    root.install_version("1.0.0", |dir| {
        write(&dir.join("a/b/c/d/f"), "x");
        Ok(())
    })
    .unwrap();
    assert!(root.plan_uninstall().is_err());
    assert!(root.path().join("versions/1.0.0/a/b/c/d/f").is_file());
}

#[test]
fn a_name_equal_to_the_pointer_temp_file_is_refused() {
    let mut clashes = vec!["current.tmp"];
    if cfg!(windows) {
        clashes.push("CURRENT.TMP");
    }
    for clash in clashes {
        let mut layout = layout();
        layout.versions_dir_name = clash.to_owned();
        assert!(layout.validate().is_err(), "{clash}");
    }
}

#[test]
fn a_linked_product_root_is_refused_and_its_target_kept() {
    let base = base();
    let root = layout()
        .root(&base.join("a").join("ai-develop-setup"), &[])
        .unwrap();
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let plan = root.plan_uninstall().unwrap();
    let real = base.join("real");
    fs::rename(root.path(), &real).unwrap();
    folder_link(root.path(), &real);

    assert!(root.plan_uninstall().is_err());
    assert!(root.uninstall(&plan).is_err());
    assert!(real.join("versions/1.0.0/f").is_file());
    assert!(real.join("current").is_file());
}

#[test]
fn an_empty_or_relative_xdg_data_home_falls_back_to_home() {
    let home = base();
    let fallback = Some(home.join(".local/share"));
    for bad in ["", "relative/data"] {
        let got = xdg_data_dir(Some(bad.into()), Some(home.clone().into()));
        assert_eq!(got, fallback, "{bad:?}");
    }
    let xdg = home.join("xdg");
    let got = xdg_data_dir(Some(xdg.clone().into()), Some(home.clone().into()));
    assert_eq!(got, Some(xdg));
    assert_eq!(xdg_data_dir(None, Some(home.into())), fallback);
}

#[test]
fn a_stale_pointer_temp_linked_elsewhere_leaves_its_target_intact() {
    let base = base();
    let outside = base.join("outside.txt");
    write(&outside, "mine");
    let root = root_in(&base);
    fs::create_dir_all(root.path()).unwrap();
    fs::hard_link(&outside, root.path().join("current.tmp")).unwrap();

    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    assert!(!root.path().join("current.tmp").exists());
}

/// A process killed during `populate` leaves the staging folder; the documented recovery clears it.
#[test]
fn a_leftover_staging_folder_is_cleared_by_reinstall_and_by_uninstall() {
    let root = root_in(&base());
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let staging = root.path().join("versions/.2.0.0.partial");
    write(&staging.join("half"), "x");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));

    let plan = root.plan_uninstall().unwrap();
    assert!(plan.entries().any(|entry| entry == staging.join("half")));

    root.install_version("2.0.0", |dir| fs::write(dir.join("f"), "2"))
        .unwrap();
    assert!(!staging.exists());
    assert!(!root.path().join("versions/2.0.0/half").exists());

    write(&root.path().join("versions/.3.0.0.partial/half"), "x");
    let plan = root.plan_uninstall().unwrap();
    root.uninstall(&plan).unwrap();
    assert!(!root.path().exists());
}

#[test]
fn rejected_plan_leaves_pointer_and_all_installed_files_intact() {
    let base = base();
    let outside = base.join("outside");
    write(&outside.join("keep.txt"), "keep");
    let root = root_in(&base);
    root.install_version("1.0.0", |dir| {
        write(&dir.join("f"), "1");
        write(&dir.join("g"), "2");
        Ok(())
    })
    .unwrap();
    let plan = root.plan_uninstall().unwrap();

    let f = root.path().join("versions/1.0.0/f");
    fs::remove_file(&f).unwrap();
    folder_link(&f, &outside);

    assert!(root.uninstall(&plan).is_err());
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
    assert!(root.path().join("current").is_file());
    assert_eq!(
        fs::read_to_string(root.path().join("versions/1.0.0/g")).unwrap(),
        "2"
    );
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn a_version_dir_swapped_for_a_link_after_planning_keeps_outside_files() {
    let base = base();
    let outside = base.join("outside");
    write(&outside.join("f"), "outside");
    let root = root_in(&base);
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let plan = root.plan_uninstall().unwrap();

    let version_dir = root.path().join("versions/1.0.0");
    fs::rename(&version_dir, base.join("backup")).unwrap();
    folder_link(&version_dir, &outside);

    // Each file must be refused even before the separate check of the planned directories.
    assert!(root.check_planned_file(&version_dir.join("f")).is_err());
    assert!(root.uninstall(&plan).is_err());
    assert_eq!(fs::read_to_string(outside.join("f")).unwrap(), "outside");
    assert_eq!(root.current_version().unwrap().as_deref(), Some("1.0.0"));
}

#[test]
fn a_linked_ancestor_above_the_product_root_is_still_allowed() {
    let base = base();
    let real_parent = base.join("real");
    fs::create_dir_all(&real_parent).unwrap();
    let link_parent = base.join("linked");
    folder_link(&link_parent, &real_parent);

    let root = layout().root_in(&link_parent, &[]).unwrap();
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "1"))
        .unwrap();
    let plan = root.plan_uninstall().unwrap();
    root.uninstall(&plan).unwrap();
    assert!(!root.path().exists());
}

#[test]
fn a_checked_removal_stays_in_the_directory_it_opened() {
    let base = base();
    let root = root_in(&base);
    root.install_version("1.0.0", |dir| fs::write(dir.join("f"), "installed"))
        .unwrap();
    let version = root.path().join("versions/1.0.0");
    let file = version.join("f");
    let outside = base.join("outside");
    write(&outside.join("f"), "outside");
    let entry = root.check_planned_file(&file).unwrap();
    let moved = fs::rename(&version, base.join("saved"));
    #[cfg(windows)]
    assert!(moved.is_err());
    #[cfg(unix)]
    {
        moved.unwrap();
        folder_link(&version, &outside);
    }
    entry.remove().unwrap();
    #[cfg(unix)]
    assert!(!base.join("saved/f").exists());
    #[cfg(windows)]
    assert!(!file.exists());
    assert_eq!(fs::read_to_string(outside.join("f")).unwrap(), "outside");
}
