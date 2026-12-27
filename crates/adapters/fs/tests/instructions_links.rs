//! Hard links, symbolic links and junctions at or above an instructions file.

mod common;
mod instructions_support;

use std::fs;
use std::path::Path;

use ads_adapter_fs::instructions::{Error, Step, Tool};
use ads_core::gate::Decision;
use common::{Sandbox, folder_link};
use instructions_support::{BLOCK_V1, BLOCK_V2, DAY, allow, claude, names, targets};

#[test]
fn a_hard_linked_file_is_refused() {
    let sandbox = Sandbox::new("instructions-hard-link");
    let (file, targets) = claude(&sandbox);
    let elsewhere = sandbox.outside.join("other.md");
    fs::write(&elsewhere, BLOCK_V1).unwrap();
    fs::hard_link(&elsewhere, &file).unwrap();
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::NotPlainFile)
    ));
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), BLOCK_V1);
}

#[test]
fn a_linked_file_is_refused() {
    let sandbox = Sandbox::new("instructions-file-link");
    let (file, targets) = claude(&sandbox);
    let elsewhere = sandbox.outside.join("other.md");
    fs::write(&elsewhere, BLOCK_V1).unwrap();
    if !common::symlink(&file, &elsewhere) {
        return;
    }
    assert!(targets.plan(&file, BLOCK_V2).is_err());
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), BLOCK_V1);
}

#[cfg(windows)]
#[test]
fn a_registered_folder_that_is_a_junction_is_refused() {
    let sandbox = Sandbox::new("instructions-junction");
    let link = sandbox.path("profile");
    common::junction(&link, &sandbox.outside);
    let file = link.join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(!sandbox.outside.join("CLAUDE.md").exists());
    assert!(sandbox.sentinel_is_intact());
}

#[cfg(unix)]
#[test]
fn a_registered_folder_that_is_a_symlink_is_refused() {
    let sandbox = Sandbox::new("instructions-folder-link");
    let link = sandbox.path("profile");
    assert!(common::symlink(&link, &sandbox.outside));
    let file = link.join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(sandbox.sentinel_is_intact());
}

#[test]
fn a_link_above_the_registered_folder_is_refused() {
    let sandbox = Sandbox::new("instructions-ancestor-link");
    let deep = sandbox.outside.join("deep");
    fs::create_dir(&deep).unwrap();
    let link = sandbox.path("chain");
    if !folder_link(&link, &sandbox.outside) {
        return;
    }
    let file = link.join("deep").join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(names(&deep).is_empty());
    assert!(sandbox.sentinel_is_intact());
}

#[test]
fn a_link_put_above_the_folder_after_the_plan_is_refused_on_apply() {
    let sandbox = Sandbox::new("instructions-ancestor-swap");
    let real = sandbox.dir("chain/deep");
    let file = real.join("CLAUDE.md");
    fs::write(&file, BLOCK_V1).unwrap();
    let targets = targets(&[(Tool::Claude, &file)]);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    // The same text elsewhere: only the walk from the root tells the two folders apart.
    let deep = sandbox.outside.join("deep");
    fs::create_dir(&deep).unwrap();
    fs::write(deep.join("CLAUDE.md"), BLOCK_V1).unwrap();
    fs::rename(sandbox.path("chain"), sandbox.path("chain-real")).unwrap();
    if !folder_link(&sandbox.path("chain"), &sandbox.outside) {
        return;
    }

    assert!(matches!(
        targets.apply(&plan, DAY, allow),
        Err(Error::BadFolder)
    ));
    assert_eq!(names(&deep), ["CLAUDE.md"]);
    assert_eq!(
        fs::read_to_string(deep.join("CLAUDE.md")).unwrap(),
        BLOCK_V1
    );
    assert!(sandbox.sentinel_is_intact());
}

/// Applies a replace plan while the gate, at `at`, gives the file a second name outside.
fn hard_link_at_gate(test: &str, at: fn(&Step<'_>) -> bool) {
    let sandbox = Sandbox::new(test);
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let alias = sandbox.outside.join("alias.md");
    let result = targets.apply(&plan, DAY, |step| {
        if at(&step) {
            fs::hard_link(&file, &alias).unwrap();
        }
        Decision::Allowed
    });
    assert!(matches!(result, Err(Error::NotPlainFile)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V1);
    assert_eq!(fs::read_to_string(&alias).unwrap(), BLOCK_V1);
}

#[test]
fn a_hard_link_made_while_the_write_is_decided_is_refused_before_writing() {
    hard_link_at_gate("instructions-hard-link-at-write", |step| {
        matches!(step, Step::Write { .. })
    });
}

#[test]
fn a_hard_link_made_while_the_copy_is_decided_is_refused_before_writing() {
    hard_link_at_gate("instructions-hard-link-at-copy", |step| {
        matches!(step, Step::Backup { .. })
    });
}

/// Applies a create plan while the gate puts `plant` at the name, pointing to a missing
/// entry outside: the file is not created there.
fn link_at_gate_on_create(test: &str, plant: fn(&Path, &Path) -> bool) {
    let sandbox = Sandbox::new(test);
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let planted = sandbox.outside.join("planted.md");
    let mut linked = false;
    let result = targets.apply(&plan, DAY, |step| {
        if let Step::Write { into } = step {
            linked = plant(into, &planted);
        }
        Decision::Allowed
    });
    if !linked {
        return;
    }
    assert!(!planted.exists(), "created through the link");
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
}

/// Applies a replace plan while the gate puts `plant` at the first name of the copy,
/// pointing to a missing entry outside: the copy takes the next name instead.
fn link_at_gate_on_copy(test: &str, plant: fn(&Path, &Path) -> bool) {
    let sandbox = Sandbox::new(test);
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let planted = sandbox.outside.join("planted-copy.md");
    let (mut asked, mut linked) = (0, false);
    let result = targets.apply(&plan, DAY, |step| {
        if let Step::Backup { into, .. } = step {
            asked += 1;
            if asked == 1 {
                linked = plant(into, &planted);
            }
        }
        Decision::Allowed
    });
    if !linked {
        return;
    }
    assert!(!planted.exists(), "copy created through the link");
    let backup = result.unwrap().backup.unwrap();
    assert_eq!(backup.file_name().unwrap(), "CLAUDE.md.antes-2026-12-03-2");
    assert_eq!(fs::read_to_string(&backup).unwrap(), BLOCK_V1);
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V2.trim_end());
}

#[test]
fn a_dangling_file_link_put_while_the_gate_decides_is_not_followed_on_create() {
    link_at_gate_on_create("instructions-file-link-create", common::symlink);
}

#[test]
fn a_dangling_file_link_put_while_the_gate_decides_is_not_followed_on_copy() {
    link_at_gate_on_copy("instructions-file-link-copy", common::symlink);
}
