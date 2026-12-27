//! Names and attributes: beyond ASCII, long, read only, and spelled in another case.
//! Always inside the folder of the test (see `common`).

mod common;
mod review_support;

use std::fs;

#[cfg(windows)]
use ads_adapter_fs::Reason;
#[cfg(windows)]
use ads_core::gate::OperationRequest;

#[cfg(windows)]
use common::{Request, estimate, tree};
use common::{Sandbox, through_gate};
#[cfg(windows)]
use review_support::QUARANTINE_OFF;
use review_support::{batch_of, delete, execute, restore, work_tree};

// ---- names -------------------------------------------------------------------------------------

#[test]
fn names_outside_ascii_and_long_names_go_and_come_back() {
    let sandbox = Sandbox::new("names");
    let long = "n".repeat(30);
    sandbox.file("work/ação é/файл 日本.txt", "unicode");
    sandbox.file(&format!("work/{long}/{long}.txt"), "long");
    sandbox.file("work/with space/a.b.c", "dots");
    let before = work_tree(&sandbox);
    let policy = sandbox.policy("");
    let long_target = format!("work/{long}");
    let flow = through_gate(
        &policy,
        delete(
            &sandbox,
            "act-1",
            &["work/ação é", &long_target, "work/with space/a.b.c"],
        ),
    );
    let (_, batch_text) = batch_of(&sandbox, &flow, "act-1");
    execute(&mut sandbox.executor(""), flow).unwrap();
    assert_eq!(work_tree(&sandbox).len(), 1);
    let flow = through_gate(&policy, restore(&sandbox, "act-2", &batch_text));
    execute(&mut sandbox.executor(""), flow).unwrap();
    assert_eq!(work_tree(&sandbox), before);
}

#[test]
fn a_read_only_file_goes_like_any_other() {
    let sandbox = Sandbox::new("readonly");
    let overrides = common::DELETE_POLICY;
    let file = sandbox.file("work/tree/locked.txt", "x");
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions).unwrap();
    let flow = through_gate(
        &sandbox.policy(overrides),
        delete(&sandbox, "act-1", &["work/tree"]),
    );
    execute(&mut sandbox.executor(overrides), flow).unwrap();
    assert!(!sandbox.path("work/tree").exists());
}

/// Windows reaches one entry by more than one spelling. Only the spelling the folder lists is
/// accepted: another case is refused, so the text the gate judged is the entry that is opened.
#[cfg(windows)]
#[test]
fn another_case_of_a_name_is_refused() {
    let sandbox = Sandbox::new("case");
    sandbox.file("work/Build/out.txt", "text");
    let before = tree(&sandbox.root);
    for (action_id, target) in [("act-1", "work/build"), ("act-2", "work/BUILD/out.txt")] {
        let flow = through_gate(&sandbox.policy(""), delete(&sandbox, action_id, &[target]));
        let failure = execute(&mut sandbox.executor(""), flow).unwrap_err();
        assert_eq!(failure.reason, Reason::NotPhysical, "{target}: {failure}");
        assert_eq!(tree(&sandbox.root), before);
    }
    // A work root in another case is another folder as far as the executor goes.
    let flow = through_gate(
        &sandbox.policy(""),
        Request {
            action_id: "act-3",
            operation: OperationRequest::DeleteRecursive,
            work_root: sandbox.text("WORK"),
            targets: vec![sandbox.text("WORK/Build")],
            estimate: estimate(50, 4096),
        },
    );
    let failure = execute(&mut sandbox.executor(""), flow).unwrap_err();
    assert_eq!(failure.reason, Reason::NotPhysical, "{failure}");
    assert_eq!(tree(&sandbox.root), before);
}

/// A folder that tells `Data` from `data` (case sensitivity turned on for it): the plan names
/// one of the two, and only that one goes.
#[cfg(windows)]
#[test]
fn in_a_case_sensitive_folder_only_the_named_entry_goes() {
    let sandbox = Sandbox::new("casesensitive");
    let folder = sandbox.dir("work/cs");
    let enabled = std::process::Command::new("fsutil.exe")
        .args(["file", "setCaseSensitiveInfo"])
        .arg(&folder)
        .arg("enable")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    let both = enabled
        && fs::create_dir(folder.join("Data")).is_ok()
        && fs::create_dir(folder.join("data")).is_ok();
    if !both {
        eprintln!("SKIPPED: this system does not make a case sensitive folder");
        return;
    }
    fs::write(folder.join("Data").join("file.txt"), "upper").unwrap();
    fs::write(folder.join("data").join("file.txt"), "lower").unwrap();
    let flow = through_gate(
        &sandbox.policy(QUARANTINE_OFF),
        delete(&sandbox, "act-1", &["work/cs/data"]),
    );
    execute(&mut sandbox.executor(QUARANTINE_OFF), flow).unwrap();
    assert!(!folder.join("data").exists());
    assert_eq!(
        fs::read_to_string(folder.join("Data").join("file.txt")).unwrap(),
        "upper"
    );
}
