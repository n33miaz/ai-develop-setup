//! The private files of the instructions block under a umask that takes the owner's read
//! right. The umask belongs to the whole process, so this test is alone in its binary.
#![cfg(target_os = "linux")]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use ads_adapter_fs::instructions::{Settings, Step, Targets, Tool};
use ads_core::gate::Decision;
use common::Sandbox;
use rustix::fs::Mode;
use rustix::process::umask;

const BLOCK: &str = "<!-- ads:begin instructions v1 -->
rule
<!-- ads:end -->
";
const NEXT: &str = "<!-- ads:begin instructions v1 -->
next rule
<!-- ads:end -->
";

#[test]
fn private_files_stay_readable_by_the_owner_under_any_umask() {
    let sandbox = Sandbox::new("instructions-umask");
    let file = sandbox.dir("profile").join("CLAUDE.md");
    let targets = Targets::new(vec![(Tool::Claude, file.clone())], Settings::defaults()).unwrap();
    let allow = |_: Step<'_>| Decision::Allowed;

    let before = umask(Mode::from_raw_mode(0o400));
    let created = targets
        .plan(&file, BLOCK)
        .and_then(|plan| targets.apply(&plan, "2026-12-03", allow));
    let replaced = targets
        .plan(&file, NEXT)
        .and_then(|plan| targets.apply(&plan, "2026-12-03", allow));
    umask(before);

    created.unwrap();
    let applied = replaced.unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600, "the created file");
    assert_eq!(mode(&applied.backup.unwrap()), 0o600, "the copy");
}
