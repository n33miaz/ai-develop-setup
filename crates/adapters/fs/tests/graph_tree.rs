//! The workspace view of the graph scan, on real folders.

mod common;

use std::fs;

use ads_adapter_fs::WorkspaceTree;
use ads_core::graph::scan::{DEFAULT_SCAN_POLICY, ListedKind, Place, ScanPolicy, Tree, scan};
use ads_core::graph::{DEFAULT_POLICY, EdgeKind, GraphPolicy, LinkKind};

use common::{SENTINEL, SENTINEL_TEXT, Sandbox};

#[test]
fn lists_metadata_within_the_limit_and_reads_within_the_size() {
    let sandbox = Sandbox::new("graph-list");
    sandbox.file("notes/a.md", "abc");
    sandbox.file("notes/b.md", "abcd");
    let tree = WorkspaceTree::open(&sandbox.fence).unwrap();

    let listing = tree.list("notes", 10).unwrap();
    assert!(!listing.more);
    assert_eq!(listing.examined, 2);
    let first = &listing.entries[0];
    assert_eq!(
        (first.name.as_str(), first.kind),
        ("a.md", ListedKind::File)
    );
    assert_eq!(first.size, Some(3));
    assert!(first.date.is_some_and(|seconds| seconds > 0));

    let cut = tree.list("notes", 1).unwrap();
    assert!(cut.more);
    assert_eq!((cut.entries.len(), cut.examined), (1, 1));

    assert_eq!(tree.read("notes/a.md", 3).as_deref(), Some("abc"));
    assert_eq!(tree.read("notes/b.md", 3), None);
    assert!(tree.list("missing", 10).is_none());
    assert!(tree.list("..", 10).is_none());
    assert_eq!(tree.read("../outside/sentinel", 100), None);
}

#[test]
fn names_a_folder_link_and_never_enters_it() {
    let sandbox = Sandbox::new("graph-link");
    let link = sandbox.fence.join("away");
    #[cfg(windows)]
    common::junction(&link, &sandbox.outside);
    #[cfg(not(windows))]
    if !common::symlink(&link, &sandbox.outside) {
        return;
    }
    let tree = WorkspaceTree::open(&sandbox.fence).unwrap();

    let listing = tree.list("", 10).unwrap();
    assert_eq!(listing.left_out, ["away"]);
    assert!(listing.entries.iter().all(|entry| entry.name != "away"));
    assert!(tree.list("away", 10).is_none());
    assert_eq!(tree.read(&format!("away/{SENTINEL}"), 100), None);
    let outside = fs::read_to_string(sandbox.outside.join(SENTINEL)).unwrap();
    assert_eq!(outside, SENTINEL_TEXT);
}

#[test]
fn a_scan_of_a_folder_links_files_and_leaves_secrets_and_hidden_folders_alone() {
    let sandbox = Sandbox::new("graph-scan");
    sandbox.file("index.md", "[plan](docs/plan.md) and `docs/data.csv`");
    sandbox.file("docs/plan.md", "see [home](../index.md)");
    sandbox.file("docs/data.csv", "1");
    sandbox.file("secrets.md", "[plan](docs/plan.md)");
    sandbox.file("private/inner.md", "[home](../index.md)");
    let tree = WorkspaceTree::open(&sandbox.fence).unwrap();
    let hidden = DEFAULT_POLICY.replace("opaque_folders = []", "opaque_folders = [\"private\"]");
    let result = scan(
        &GraphPolicy::from_toml(&hidden).unwrap(),
        &ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).unwrap(),
        Place {
            root: tree.root(),
            cli_profiles: &[],
        },
        &tree,
    );

    let nodes = &result.graph.nodes;
    let mut links: Vec<(&str, &str, LinkKind)> = result
        .graph
        .edges
        .iter()
        .filter_map(|edge| match edge.kind {
            EdgeKind::Reference(kind) => Some((
                nodes[edge.from].id.as_str(),
                nodes[edge.to].id.as_str(),
                kind,
            )),
            EdgeKind::Contains => None,
        })
        .collect();
    links.sort_by_key(|(from, to, _)| (*from, *to));
    assert_eq!(
        links,
        [
            ("docs/plan.md", "index.md", LinkKind::Link),
            ("index.md", "docs/data.csv", LinkKind::Path),
            ("index.md", "docs/plan.md", LinkKind::Link),
        ]
    );
    assert!(nodes.iter().any(|node| node.id == "private"));
    assert!(nodes.iter().all(|node| !node.id.contains("inner")));
    assert_eq!(result.skipped.secrets, 1);
    assert_eq!(result.skipped.unreadable, 0);
}
