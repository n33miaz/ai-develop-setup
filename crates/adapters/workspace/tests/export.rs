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

const POLICIES: [(&str, &str); 2] = [
    ("--graph-policy", DEFAULT_POLICY),
    ("--scan-policy", DEFAULT_SCAN_POLICY),
];

fn export_with(root: &Path, flag: &str, path: &Path) -> Output {
    export(&[root.as_os_str(), flag.as_ref(), path.as_os_str()])
}

#[test]
fn takes_no_option_path_named_as_a_login_or_a_secret() {
    let root = scratch("export-named-root");
    file(&root, "a.md", "text");
    let folder = scratch("export-named");
    let alias = scratch("export-named-alias").join("alias");
    link_folder(&folder.join(".ssh"), &alias);
    for name in [
        "token.toml",
        "TOKEN.toml",
        "graph.key",
        ".env",
        "auth.json",
        "Auth.JSON",
        ".credentials.json",
        "oauth_creds.json",
        ".claude.json",
        ".ssh/graph.toml",
        "auth.json/graph.toml",
    ] {
        for (flag, text) in POLICIES {
            let folder = scratch("export-named");
            file(&folder, name, text);
            refused(&export_with(&root, flag, &folder.join(name)), " is in ");
        }
        let target = folder.join(name);
        fs::create_dir_all(target.parent().expect("parent")).expect("folder");
        refused(&export_with(&root, "--out", &target), " is in ");
        assert!(!target.exists());
    }
    for (flag, text) in POLICIES {
        file(&folder, ".ssh/plain.toml", text);
        let path = alias.join("plain.toml");
        refused(&export_with(&root, flag, &path), " is in ");
    }
}

#[test]
fn applies_the_extra_secret_markers_to_the_other_options() {
    let root = scratch("export-marker-root");
    file(&root, "a.md", "text");
    let folder = scratch("export-marker");
    let rules = DEFAULT_SCAN_POLICY.replace(
        "extra_secret_markers = []",
        "extra_secret_markers = [\"hush\"]",
    );
    file(&folder, "scan.toml", &rules);
    file(&folder, "hush.toml", DEFAULT_POLICY);
    let scan = folder.join("scan.toml");
    for (flag, name) in [("--graph-policy", "hush.toml"), ("--out", "hush.json")] {
        let path = folder.join(name);
        let output = export(&[
            root.as_os_str(),
            "--scan-policy".as_ref(),
            scan.as_os_str(),
            flag.as_ref(),
            path.as_os_str(),
        ]);
        refused(&output, " is in ");
    }
}

#[test]
fn refuses_an_option_path_with_a_part_that_cannot_be_looked_up() {
    let root = scratch("export-lookup-root");
    file(&root, "a.md", "text");
    let folder = scratch("export-lookup");
    file(&folder, "plain.txt", "text");
    link_folder(&folder.join("gone"), &folder.join("dangling"));
    for path in ["missing/new", "plain.txt/new", "dangling/new"] {
        for flag in ["--graph-policy", "--scan-policy", "--out"] {
            let output = export_with(&root, flag, &folder.join(path));
            refused(&output, "cannot be resolved");
        }
    }
    for (flag, _) in POLICIES {
        let output = export_with(&root, flag, &folder.join("missing.toml"));
        refused(&output, "cannot be resolved");
    }
    let output = export_with(&root, "--out", &folder.join("dangling"));
    refused(&output, "cannot create");
    assert!(!folder.join("gone").exists());
}

/// The shell keeps `work` as its current folder after the way to it is closed,
/// so a relative path still opens what an absolute one cannot reach.
#[cfg(unix)]
#[test]
fn refuses_a_relative_path_below_an_ancestor_that_cannot_be_traversed() {
    use std::os::unix::fs::PermissionsExt;

    let root = scratch("export-closed-root");
    file(&root, "a.md", "text");
    let closed = scratch("export-closed");
    for (_, text) in POLICIES {
        file(&closed, "work/.codex/a.md", "text");
        let name = if text == DEFAULT_POLICY {
            "graph"
        } else {
            "scan"
        };
        file(&closed, &format!("work/.codex/{name}.toml"), text);
    }
    link_folder(Path::new(".codex"), &closed.join("work/alias"));
    let run = |args: [&str; 2]| {
        Command::new("sh")
            .args(["-c", "chmod 000 .. && exec \"$@\"", "sh"])
            .arg(env!("CARGO_BIN_EXE_ads-graph-export"))
            .arg(&root)
            .args(args)
            .current_dir(closed.join("work"))
            .output()
            .expect("run")
    };
    let open = || fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).expect("open");
    let mut outputs = Vec::new();
    for args in [
        ["--graph-policy", "alias/graph.toml"],
        ["--scan-policy", "alias/scan.toml"],
        ["--out", "alias/new.json"],
    ] {
        outputs.push(run(args));
        open();
    }
    assert!(!closed.join("work/.codex/new.json").exists());
    for output in outputs {
        // The superuser crosses the closed folder and is stopped by the link.
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(
            error.contains("cannot be resolved") || error.contains("AI CLI folder"),
            "{error}"
        );
    }
}

#[cfg(unix)]
#[test]
fn refuses_a_profile_that_cannot_be_resolved() {
    let root = scratch("export-loop");
    file(&root, "a.md", "text");
    let link = scratch("export-loop-link").join("loop");
    link_folder(&link, &link);
    refused(&export_with(&root, "--cli-profile", &link), "--cli-profile");
}

#[cfg(unix)]
#[test]
fn refuses_a_name_that_is_not_text_by_what_can_be_read_of_it() {
    use std::os::unix::ffi::OsStrExt;

    let root = scratch("export-bytes-root");
    file(&root, "a.md", "text");
    let path = scratch("export-bytes").join(OsStr::from_bytes(b"token\xff.toml"));
    // Some file systems take only names that are text.
    if fs::write(&path, DEFAULT_POLICY).is_ok() {
        refused(&export_with(&root, "--graph-policy", &path), " is in ");
    }
}

#[test]
fn refuses_a_policy_that_is_not_a_regular_file() {
    let root = scratch("export-kind-root");
    file(&root, "a.md", "text");
    let folder = scratch("export-kind");
    for (flag, _) in POLICIES {
        refused(&export_with(&root, flag, &folder), "not a regular file");
    }
}

#[cfg(unix)]
#[test]
fn refuses_a_pipe_as_a_policy_without_waiting_for_a_writer() {
    let root = scratch("export-pipe-root");
    file(&root, "a.md", "text");
    let folder = scratch("export-pipe");
    let pipe = folder.join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status().expect("mkfifo");
    assert!(made.success());
    for (flag, _) in POLICIES {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ads-graph-export"))
            .arg(&root)
            .arg(flag)
            .arg(&pipe)
            .stderr(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("run");
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while child.try_wait().expect("state").is_none() {
            if std::time::Instant::now() > limit {
                child.kill().expect("kill");
                child.wait().expect("ended");
                panic!("{flag} waits for a writer");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let output = child.wait_with_output().expect("output");
        refused(&output, "not a regular file");
    }
}

#[test]
fn adds_the_pages_of_a_memory_folder_and_their_links() {
    let root = scratch("export-memory-space");
    let memory = scratch("export-memory-pages");
    file(&root, "plan.md", "text");
    file(&memory, "index.md", "[[note]]");
    file(&memory, "note.md", "`plan.md`");
    let args = [root.as_os_str(), OsStr::new("--memory"), memory.as_os_str()];
    let document = document(&export(&args));
    assert_eq!(ids(&document), ["plan.md", "index.md", "note.md"]);
    assert_eq!(document["nodes"][1]["kind"], "memory");
    let edges = document["edges"].as_array().expect("edges");
    assert_eq!(edges.len(), 2);
}

#[test]
fn refuses_a_memory_folder_that_overlaps_the_workspace_or_is_a_cli_folder() {
    let base = scratch("export-memory-refused");
    file(&base, "space/memory/page.md", "text");
    file(&base, ".claude/memory/page.md", "text");
    let space = base.join("space");
    for (folder, pages, reason) in [
        (&space, space.join("memory"), "apart from the workspace"),
        (&space, base.clone(), "apart from the workspace"),
        (&space, base.join(".claude/memory"), "an AI CLI folder"),
    ] {
        let args = [
            folder.as_os_str(),
            OsStr::new("--memory"),
            pages.as_os_str(),
        ];
        refused(&export(&args), reason);
    }
}

#[cfg(unix)]
#[test]
fn refuses_to_go_back_out_of_a_regular_file() {
    let root = scratch("export-dotdot-root");
    file(&root, "a.md", "text");
    let folder = scratch("export-dotdot");
    file(&folder, "plain.txt", "text");
    for (flag, text) in POLICIES {
        file(&folder, "policy.toml", text);
        let path = folder.join("plain.txt/../policy.toml");
        refused(&export_with(&root, flag, &path), "cannot be resolved");
    }
    let output = export_with(&root, "--out", &folder.join("plain.txt/../new"));
    refused(&output, "cannot be resolved");
    assert!(!folder.join("new").exists());
}

/// Windows drops `name\..` from a path before opening it.
#[test]
fn judges_the_names_that_dot_dot_takes_out_of_a_path() {
    let root = scratch("export-removed-root");
    file(&root, "a.md", "text");
    let folder = scratch("export-removed");
    let rules = DEFAULT_SCAN_POLICY.replace(
        "extra_secret_markers = []",
        "extra_secret_markers = [\"hush\"]",
    );
    file(&folder, "scan.toml", &rules);
    file(&folder, "graph.toml", DEFAULT_POLICY);
    let scan = folder.join("scan.toml");
    let profile = folder.join("profile");
    for name in ["hush", ".ssh", "auth.json", ".codex", "profile"] {
        fs::create_dir(folder.join(name)).expect("folder");
        let through = folder.join(name).join("..");
        for (flag, file) in [("--graph-policy", "graph.toml"), ("--out", "new.json")] {
            let path = through.join(file);
            let output = export(&[
                root.as_os_str(),
                "--scan-policy".as_ref(),
                scan.as_os_str(),
                "--cli-profile".as_ref(),
                profile.as_os_str(),
                flag.as_ref(),
                path.as_os_str(),
            ]);
            refused(&output, " is in ");
        }
    }
    assert!(!folder.join("new.json").exists());
}

#[test]
fn adds_the_tasks_of_a_record_list_without_their_titles() {
    let root = scratch("export-tasks-root");
    file(&root, "plan.md", "text");
    let folder = scratch("export-tasks");
    let record = r#"[{"version":3,"id":"task-01","queue_id":"queue-01",
        "origin":{"kind":"manual","request_id":"request-01"},
        "title":"Quietly review `plan.md`","workspace_alias":"docs","tool":null,
        "state":"queued","attempts":0,"attempt_limit":1,
        "created_at":"2030-01-02T03:04:05Z","updated_at":"2030-01-02T03:04:05Z"}]"#;
    file(&folder, "tasks.json", record);
    file(&folder, "broken.json", r#"[{"title":"Quietly"#);
    let run = |name: &str| {
        let path = folder.join(name);
        export(&[root.as_os_str(), "--tasks".as_ref(), path.as_os_str()])
    };

    let output = run("tasks.json");
    let document = document(&output);
    assert_eq!(ids(&document), ["plan.md", "task-01"]);
    assert_eq!(document["edges"][0]["kind"], "name");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("Quietly"));

    let broken = run("broken.json");
    refused(&broken, "--tasks: not a list of queue task records");
    assert!(!String::from_utf8_lossy(&broken.stderr).contains("Quietly"));
}
