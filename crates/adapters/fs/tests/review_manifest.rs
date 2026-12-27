//! The manifest of a batch: one that would not be read back, or is a link.
//! Always inside the folder of the test (see `common`).

mod common;
mod review_support;

use std::fs;

use ads_adapter_fs::{MANIFEST_NAME, Manifest, Reason, Stage};

use common::{Sandbox, through_gate, tree};
use review_support::{batch_of, delete, execute, restore, work_tree};

// ---- the manifest ------------------------------------------------------------------------------

#[test]
fn a_manifest_that_would_not_be_read_back_refuses_before_any_change() {
    let sandbox = Sandbox::new("manifestsize");
    let names: Vec<String> = (0..12).map(|n| format!("work/target-{n}.txt")).collect();
    for name in &names {
        sandbox.file(name, "x");
    }
    let targets: Vec<&str> = names.iter().map(String::as_str).collect();
    let small = common::limits("max_manifest_bytes = 1024");
    let before = tree(&sandbox.root);
    let before_work = work_tree(&sandbox);

    let flow = through_gate(&sandbox.policy(""), delete(&sandbox, "act-1", &targets));
    let mut executor = sandbox.executor("").with_limits(small.clone());
    assert_eq!(
        executor.rehearse(&flow.permit).unwrap_err().reason,
        Reason::ManifestTooLarge
    );
    let failure = execute(&mut executor, flow).unwrap_err();
    assert_eq!(failure.reason, Reason::ManifestTooLarge);
    assert_eq!(failure.stage, Stage::Checks);
    assert!(failure.report.untouched());
    assert_eq!(tree(&sandbox.root), before);

    // With the shipped limit the same batch is made, and its manifest is read back.
    let flow = through_gate(&sandbox.policy(""), delete(&sandbox, "act-2", &targets));
    let (batch, batch_text) = batch_of(&sandbox, &flow, "act-2");
    execute(&mut sandbox.executor(""), flow).unwrap();
    let written = fs::metadata(sandbox.path(&format!("{batch}/{MANIFEST_NAME}")))
        .unwrap()
        .len();
    assert!(written > 1024);

    // An executor that reads less refuses the restore, reading no more than its limit.
    let flow = through_gate(&sandbox.policy(""), restore(&sandbox, "act-3", &batch_text));
    let failure = execute(&mut sandbox.executor("").with_limits(small), flow).unwrap_err();
    assert_eq!(failure.reason, Reason::ManifestInvalid);
    assert!(failure.detail.contains("too large"), "{failure}");
    let flow = through_gate(&sandbox.policy(""), restore(&sandbox, "act-4", &batch_text));
    execute(&mut sandbox.executor(""), flow).unwrap();
    assert_eq!(work_tree(&sandbox), before_work);
}

/// The manifest of a batch replaced by a link to a file outside that reads as a good one.
#[test]
fn a_manifest_that_is_a_link_is_not_read() {
    let sandbox = Sandbox::new("manifestlink");
    let policy = sandbox.policy("");
    sandbox.file("work/build/out.txt", "text");
    let flow = through_gate(&policy, delete(&sandbox, "act-1", &["work/build"]));
    let (batch, batch_text) = batch_of(&sandbox, &flow, "act-1");
    execute(&mut sandbox.executor(""), flow).unwrap();

    let manifest = sandbox.path(&format!("{batch}/{MANIFEST_NAME}"));
    let copy = sandbox.outside.join("manifest-copy.json");
    fs::rename(&manifest, &copy).unwrap();
    if !common::symlink(&manifest, &copy) {
        return;
    }
    assert!(serde_json::from_slice::<Manifest>(&fs::read(&manifest).unwrap()).is_ok());
    let before = tree(&sandbox.root);
    let flow = through_gate(&policy, restore(&sandbox, "act-2", &batch_text));
    let mut executor = sandbox.executor("");
    assert_eq!(
        executor.rehearse(&flow.permit).unwrap_err().reason,
        Reason::ManifestInvalid
    );
    let failure = execute(&mut executor, flow).unwrap_err();
    assert_eq!(failure.reason, Reason::ManifestInvalid, "{failure}");
    assert_eq!(tree(&sandbox.root), before);
}
