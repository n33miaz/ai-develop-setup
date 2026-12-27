//! Fixtures shared by the tests of the managed instructions block.

// Each test binary uses its own part of this module.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::common::Sandbox;
use ads_adapter_fs::instructions::{Settings, Step, Targets, Tool};
use ads_core::gate::Decision;

pub const DAY: &str = "2026-12-03";
pub const BLOCK_V1: &str = "<!-- ads:begin instructions v1 -->\nold rule\n<!-- ads:end -->";
pub const BLOCK_V2: &str =
    "<!-- ads:begin instructions v2 -->\nnew rule\nsecond rule\n<!-- ads:end -->\n";

/// Names, bytes and modification times of every entry of `dir`, for "nothing was written".
pub fn snapshot(dir: &Path) -> BTreeMap<String, (Vec<u8>, SystemTime)> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            let bytes = if meta.is_file() {
                fs::read(entry.path()).unwrap()
            } else {
                Vec::new()
            };
            let name = entry.file_name().into_string().unwrap();
            (name, (bytes, meta.modified().unwrap()))
        })
        .collect()
}

pub fn allow(_: Step<'_>) -> Decision {
    Decision::Allowed
}

pub fn targets(list: &[(Tool, &Path)]) -> Targets {
    let list = list
        .iter()
        .map(|(tool, path)| (*tool, path.to_path_buf()))
        .collect();
    Targets::new(list, Settings::defaults()).unwrap()
}

pub fn claude(sandbox: &Sandbox) -> (PathBuf, Targets) {
    let file = sandbox.dir("profile").join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    (file, targets)
}

pub fn names(dir: &Path) -> Vec<String> {
    snapshot(dir).into_keys().collect()
}
