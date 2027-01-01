use super::*;

/// Never one that already exists: the caller deletes the folder with all it holds.
fn new_folder(name: &str) -> PathBuf {
    let base = std::env::temp_dir();
    let mut next = 0_u64;
    loop {
        let folder = base.join(format!("{name}-{}-{next}", std::process::id()));
        match fs::create_dir(&folder) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => next += 1,
            made => return made.map(|()| folder).expect("folder"),
        }
    }
}

#[test]
fn a_test_folder_never_reuses_one_that_already_exists() {
    let existing = new_folder("export-existing");
    let kept = existing.join("kept.txt");
    fs::write(&kept, "kept").expect("file");
    let made = new_folder("export-existing");
    assert_ne!(made, existing);
    fs::remove_dir_all(&made).expect("removed");
    assert_eq!(fs::read_to_string(&kept).expect("kept"), "kept");
    fs::remove_dir_all(&existing).expect("removed");
}

/// Stands for a short name of Windows: only the full name shows the login folder.
#[test]
fn asks_for_the_full_name_of_a_part_before_looking_into_it() {
    let root = new_folder("export-short");
    let short = root.join("CODEX-~1");
    fs::create_dir(&short).expect("folder");
    fs::write(root.join("plain.toml"), "").expect("file");
    // Followed, this child would lead out of the login folder.
    std::os::unix::fs::symlink("../plain.toml", short.join("child")).expect("link");
    let rules = ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).expect("rules");
    let guard = Guard {
        cli_profiles: &[],
        rules: &rules,
    };
    let full_name = |at: &Path| {
        let found = fs::canonicalize(at)?;
        Ok(match found.ends_with("CODEX-~1") {
            true => found.with_file_name(".codex-work"),
            false => found,
        })
    };
    let results = [
        (short.join("child"), Use::Policy),
        (short.join("missing"), Use::Policy),
        (short.join("missing"), Use::NewFile),
        (short.clone(), Use::Folder),
    ]
    .map(|(path, purpose)| guard.resolve(&path, purpose, &full_name));
    fs::remove_dir_all(&root).expect("removed");
    for result in results {
        let error = result.expect_err("refused");
        assert!(error.contains(CLI_FOLDER), "{error}");
    }
}
