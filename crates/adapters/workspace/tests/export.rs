mod common;

use std::{
    ffi::OsStr,
    fs,
    path::Path,
    process::{Command, Output},
};

use ads_core::graph::{DEFAULT_POLICY, scan::DEFAULT_SCAN_POLICY};
use common::{link_folder, scratch};
use serde_json::Value;

fn export<A: AsRef<OsStr>>(args: &[A]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ads-graph-export"))
        .args(args)
        .output()
        .expect("run")
}

fn file(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().expect("parent")).expect("folders");
    fs::write(path, text).expect("file");
}

fn document(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("one JSON document")
}

fn ids(document: &Value) -> Vec<&str> {
    let nodes = document["nodes"].as_array().expect("nodes");
    nodes
        .iter()
        .map(|node| node["id"].as_str().expect("id"))
        .collect()
}

fn refused(output: &Output, reason: &str) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(reason), "{error}");
}

#[test]
fn writes_the_record_of_a_folder_to_standard_output_with_relative_paths() {
    let root = scratch("export-stdout");
    file(&root, "index.md", "[plan](docs/plan.md)");
    file(&root, "docs/plan.md", "text");
    let output = export(&[&root]);
    let document = document(&output);
    assert_eq!(document["version"], 1);
    assert_eq!(ids(&document), ["docs/plan.md", "index.md", "docs"]);
    let edges = document["edges"].as_array().expect("edges");
    assert!(edges.iter().any(|edge| edge["kind"] == "link"));
    assert!(edges.iter().any(|edge| edge["kind"] == "contains"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("export-stdout"));
    assert!(output.stderr.is_empty());
}

#[test]
fn writes_a_new_file_and_never_overwrites_it() {
    let root = scratch("export-out");
    file(&root, "a.md", "text");
    let target = scratch("export-out-target").join("graph.json");
    let args = [root.as_os_str(), OsStr::new("--out"), target.as_os_str()];

    let first = export(&args);
    assert!(first.status.success());
    assert!(first.stdout.is_empty());
    let written = fs::read(&target).expect("written");
    let parsed: Value = serde_json::from_slice(&written).expect("JSON");
    assert_eq!(ids(&parsed), ["a.md"]);

    file(&root, "b.md", "text");
    refused(&export(&args), "cannot create");
    assert_eq!(fs::read(&target).expect("kept"), written);
}

#[test]
fn leaves_out_secrets_login_folders_and_links() {
    let root = scratch("export-excluded");
    let outside = scratch("export-outside");
    file(&outside, "elsewhere.md", "text");
    file(&root, "a.md", "[s](secrets.md) [e](away/elsewhere.md)");
    file(&root, "secrets.md", "[a](a.md)");
    file(&root, ".env", "A=1");
    file(&root, ".codex/notes.md", "text");
    link_folder(&outside, &root.join("away"));
    let output = export(&[&root]);
    let document = document(&output);
    assert_eq!(ids(&document), ["a.md"]);
    assert_eq!(document["omitted"]["unresolved_references"], 2);
    let note = String::from_utf8_lossy(&output.stderr);
    assert!(note.contains("skipped: 3 secret"), "{note}");
}

#[test]
fn leaves_out_a_configured_profile_folder() {
    let root = scratch("export-profile");
    file(&root, "a.md", "text");
    file(&root, "work/b.md", "text");
    let profile = root.join("work");
    let args = [
        root.as_os_str(),
        OsStr::new("--cli-profile"),
        profile.as_os_str(),
    ];
    assert_eq!(ids(&document(&export(&args))), ["a.md"]);

    let relative = [root.as_os_str(), "--cli-profile".as_ref(), "work".as_ref()];
    refused(&export(&relative), "--cli-profile");
}

#[test]
fn refuses_a_cli_folder_on_the_path_as_given_even_when_it_is_a_link() {
    let plain = scratch("export-cli-target");
    file(&plain, "sub/a.md", "text");
    let link = scratch("export-cli-link").join(".codex");
    link_folder(&plain, &link);
    refused(&export(&[link.join("sub")]), "AI CLI folder");
    refused(&export(&[link.join("missing")]), "AI CLI folder");
}

#[test]
fn refuses_a_cli_folder_on_the_resolved_path() {
    let root = scratch("export-cli-resolved");
    file(&root, ".codex/sub/a.md", "text");
    let link = scratch("export-cli-resolved-link").join("plain");
    link_folder(&root.join(".codex"), &link);
    refused(&export(&[link.join("sub")]), "AI CLI folder");
}

#[test]
fn refuses_a_folder_of_a_configured_profile_before_probing_it() {
    let root = scratch("export-in-profile");
    file(&root, "work/sub/a.md", "text");
    let link = scratch("export-in-profile-link").join("alias");
    link_folder(&root.join("work"), &link);
    for (profile, folder) in [
        (root.join("work"), root.join("work/missing")),
        (root.join("work"), link.join("sub")),
        (link.clone(), link.join("missing")),
    ] {
        let args = [
            folder.as_os_str(),
            "--cli-profile".as_ref(),
            profile.as_os_str(),
        ];
        refused(&export(&args), "AI CLI folder");
    }
}

#[test]
fn takes_the_scope_and_the_scan_limits_from_policy_files() {
    let root = scratch("export-policy");
    file(&root, "a.md", "[b](b.md)");
    file(&root, "b.md", "text");
    file(&root, "private/c.md", "text");
    let policies = scratch("export-policy-files");
    let graph = DEFAULT_POLICY.replace("opaque_folders = []", "opaque_folders = [\"private\"]");
    file(&policies, "graph.toml", &graph);
    let scan = DEFAULT_SCAN_POLICY.replace("max_file_bytes = 262144", "max_file_bytes = 0");
    file(&policies, "scan.toml", &scan);

    let output = export(&[
        root.as_os_str(),
        "--graph-policy".as_ref(),
        policies.join("graph.toml").as_os_str(),
        "--scan-policy".as_ref(),
        policies.join("scan.toml").as_os_str(),
    ]);
    let document = document(&output);
    assert_eq!(ids(&document), ["a.md", "b.md", "private"]);
    assert_eq!(document["edges"].as_array().expect("edges").len(), 0);

    file(&policies, "bad.toml", "nothing = 1");
    let broken = policies.join("bad.toml");
    let bad = [
        root.as_os_str(),
        "--scan-policy".as_ref(),
        broken.as_os_str(),
    ];
    refused(&export(&bad), "--scan-policy");
}

#[test]
fn refuses_what_is_not_a_plain_folder() {
    let root = scratch("export-refused");
    file(&root, "a.md", "text");
    let link = scratch("export-refused-link").join("link");
    link_folder(&root, &link);
    refused(&export(&[root.join("missing")]), "not a folder");
    refused(&export(&[root.join("a.md")]), "not a folder");
    refused(&export(&[&link]), "not a folder");
    refused(&export(&[link.join("")]), "not a folder");
}

#[test]
fn creates_no_file_when_the_folder_is_refused() {
    let root = scratch("export-no-file");
    let target = root.join("graph.json");
    let missing = root.join("missing");
    refused(
        &export(&[missing.as_os_str(), "--out".as_ref(), target.as_os_str()]),
        "not a folder",
    );
    assert!(!target.exists());
}

#[test]
fn shows_the_usage_for_wrong_arguments() {
    for args in [
        &[][..],
        &["a", "b"],
        &["a", "--out"],
        &["a", "--unknown"],
        &["a", "--out", "x", "--out", "y"],
    ] {
        refused(&export(args), "usage:");
    }
}

#[test]
fn refuses_a_secret_folder_as_the_root_or_above_it() {
    let root = scratch("export-hidden-root");
    file(&root, "secrets/sub/a.md", "text");
    let link = scratch("export-hidden-link").join("plain");
    link_folder(&root.join("secrets"), &link);
    for folder in [
        root.join("secrets"),
        root.join("secrets/sub"),
        root.join("secrets/missing"),
        link.join("sub"),
    ] {
        refused(&export(&[folder]), "secret folder");
    }
}

#[test]
fn reads_no_policy_from_a_cli_folder_or_profile() {
    let root = scratch("export-policy-root");
    file(&root, "a.md", "text");
    let profile = scratch("export-policy-profile");
    file(&profile, "graph.toml", DEFAULT_POLICY);
    file(&profile, "scan.toml", DEFAULT_SCAN_POLICY);
    let link = scratch("export-policy-alias").join("alias");
    link_folder(&profile, &link);
    for (flag, name) in [
        ("--graph-policy", "graph.toml"),
        ("--scan-policy", "scan.toml"),
    ] {
        for path in [profile.join(name), link.join(name), link.join("missing")] {
            let args = [
                root.as_os_str(),
                "--cli-profile".as_ref(),
                profile.as_os_str(),
                flag.as_ref(),
                path.as_os_str(),
            ];
            refused(&export(&args), "AI CLI folder");
        }
    }
}

#[test]
fn creates_no_file_in_a_cli_folder_or_profile() {
    let root = scratch("export-target-root");
    file(&root, "a.md", "text");
    let profile = scratch("export-target-profile");
    let link = scratch("export-target-alias").join("alias");
    link_folder(&profile, &link);
    let tool = scratch("export-target-tool");
    file(&tool, ".codex/a.md", "text");
    for target in [
        profile.join("graph.json"),
        link.join("graph.json"),
        tool.join(".codex/graph.json"),
    ] {
        let args = [
            root.as_os_str(),
            "--cli-profile".as_ref(),
            profile.as_os_str(),
            "--out".as_ref(),
            target.as_os_str(),
        ];
        refused(&export(&args), "AI CLI folder");
        assert!(!target.exists());
    }
}

#[test]
fn looks_up_nothing_in_a_profile_reached_through_a_link() {
    let root = scratch("export-probe");
    file(&root, "work/sub/a.md", "text");
    let link = scratch("export-probe-link").join("alias");
    link_folder(&root.join("work"), &link);
    let profile = root.join("work");
    for folder in [link.join("sub"), link.join("missing")] {
        let args = [
            folder.as_os_str(),
            "--cli-profile".as_ref(),
            profile.as_os_str(),
        ];
        refused(&export(&args), "AI CLI folder");
    }
}

#[test]
fn refuses_a_profile_that_is_relative_on_this_platform() {
    let root = scratch("export-foreign-profile");
    let foreign = if cfg!(windows) {
        "/profile"
    } else {
        "C:/profile"
    };
    let args = [root.as_os_str(), "--cli-profile".as_ref(), foreign.as_ref()];
    refused(&export(&args), "--cli-profile");
}

#[cfg(unix)]
#[test]
fn writes_a_file_only_its_owner_can_read() {
    use std::os::unix::fs::PermissionsExt;

    let root = scratch("export-mode");
    file(&root, "a.md", "text");
    let target = scratch("export-mode-target").join("graph.json");
    let output = export(&[root.as_os_str(), "--out".as_ref(), target.as_os_str()]);
    assert!(output.status.success());
    let mode = fs::metadata(&target).expect("written").permissions().mode();
    assert_eq!(mode & 0o077, 0);
}
