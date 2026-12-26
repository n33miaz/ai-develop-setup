use std::{cell::RefCell, collections::BTreeMap};

use ads_core::graph::scan::{
    DEFAULT_SCAN_POLICY, Listed, ListedKind, Scan, ScanPolicy, Tree, scan,
};
use ads_core::graph::{DEFAULT_POLICY, Edge, EdgeKind, GraphPolicy, LinkKind, NodeKind};

/// Files by path; records what the scan asked for.
#[derive(Default)]
struct Fake {
    files: BTreeMap<&'static str, &'static str>,
    listed: RefCell<Vec<String>>,
    read: RefCell<Vec<String>>,
}

impl Tree for Fake {
    fn list(&self, folder: &str) -> Option<Vec<Listed>> {
        self.listed.borrow_mut().push(folder.to_owned());
        let prefix = match folder {
            "" => String::new(),
            folder => format!("{folder}/"),
        };
        let mut items = BTreeMap::new();
        for path in self.files.keys().filter_map(|p| p.strip_prefix(&prefix)) {
            match path.split_once('/') {
                Some((name, _)) => items.insert(name, ListedKind::Folder),
                None => items.insert(path, ListedKind::File),
            };
        }
        Some(
            items
                .into_iter()
                .map(|(name, kind)| Listed {
                    name: name.to_owned(),
                    kind,
                    date: Some(1),
                    size: Some(2),
                })
                .collect(),
        )
    }

    fn read(&self, path: &str, _: u64) -> Option<String> {
        self.read.borrow_mut().push(path.to_owned());
        self.files.get(path).map(|text| (*text).to_owned())
    }
}

fn run(files: &[(&'static str, &'static str)], opaque: &str, rules: &str) -> (Fake, Scan) {
    let tree = Fake {
        files: files.iter().copied().collect(),
        ..Fake::default()
    };
    let policy = DEFAULT_POLICY.replace(
        "opaque_folders = []",
        &format!("opaque_folders = [{opaque}]"),
    );
    let policy = GraphPolicy::from_toml(&policy).expect("policy");
    let rules = ScanPolicy::from_toml(rules).expect("scan policy");
    let result = scan(&policy, &rules, &tree);
    (tree, result)
}

fn has(result: &Scan, from: &str, to: &str, kind: LinkKind) -> bool {
    let position = |id: &str| result.graph.nodes.iter().position(|node| node.id == id);
    match (position(from), position(to)) {
        (Some(from), Some(to)) => result.graph.edges.contains(&Edge {
            from,
            to,
            kind: EdgeKind::Reference(kind),
        }),
        _ => false,
    }
}

#[test]
fn extracts_links_cited_paths_names_and_mentions() {
    let index = "[plan](../docs/adr/0001%20a.md#top) and `docs/reports/r.md`, `notes.txt`.\n\
                 See owner/repo#7, [pr](https://github.com/Owner/Repo/pull/8 \"t\").\n\
                 ```\n[not](../skipped.md)\n```\n[out](../../x.md) [web](https://example.org/a.md)\n";
    let (_, result) = run(
        &[
            ("work/index.md", index),
            ("work/notes.txt", ""),
            ("docs/adr/0001 a.md", ""),
            ("docs/reports/r.md", ""),
            ("skipped.md", ""),
            (".git/config.txt", ""),
        ],
        "",
        DEFAULT_SCAN_POLICY,
    );
    let from = "work/index.md";
    assert!(has(&result, from, "docs/adr/0001 a.md", LinkKind::Link));
    assert!(has(&result, from, "docs/reports/r.md", LinkKind::Path));
    assert!(has(&result, from, "work/notes.txt", LinkKind::Name));
    assert!(has(&result, from, "owner/repo#7", LinkKind::Github));
    assert!(has(&result, from, "owner/repo#8", LinkKind::Github));
    assert!(!has(&result, from, "skipped.md", LinkKind::Link));
    let kind = |id: &str| {
        result
            .graph
            .nodes
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.kind)
    };
    assert_eq!(kind("docs/adr/0001 a.md"), Some(NodeKind::Decision));
    assert_eq!(kind("docs/reports/r.md"), Some(NodeKind::Report));
    assert_eq!(kind(".git/config.txt"), None);
}

#[test]
fn never_reads_secret_files_nor_lists_secret_folders() {
    let secrets = [
        ".env",
        ".env.local",
        "prod.ENV",
        "server.pem",
        "tls.key",
        "id_rsa",
        "Credentials.txt",
        "my-secrets.md",
        "api_token.txt",
        "passwords.md",
        ".npmrc",
        "private.zz-vault.md",
    ];
    let mut files: Vec<(&str, &str)> = secrets.iter().map(|path| (*path, "`a.md`")).collect();
    files.extend([("a.md", ""), (".ssh/notes.md", ""), ("secrets/n.md", "")]);
    // The fixed rules do not depend on the configured extensions or markers.
    let rules = DEFAULT_SCAN_POLICY
        .replace(
            "[\"md\", \"markdown\", \"txt\"]",
            "[\"md\", \"txt\", \"env\", \"local\", \"pem\", \"key\", \"npmrc\"]",
        )
        .replace(
            "extra_secret_markers = []",
            "extra_secret_markers = [\"ZZ-Vault\"]",
        );
    let (tree, result) = run(&files, "", &rules);
    assert_eq!(*tree.read.borrow(), ["a.md"]);
    assert_eq!(*tree.listed.borrow(), [""]);
    assert_eq!(result.skipped.secrets, secrets.len() + 2);
    assert!(result.graph.edges.is_empty());
}

#[test]
fn never_enters_folders_outside_the_scope() {
    let (tree, result) = run(
        &[
            ("index.md", "[in](work/Private/deep/a.md)"),
            ("work/Private/deep/a.md", "owner/repo#1"),
            ("work/Private/b.md", ""),
        ],
        "\"work/private\"",
        DEFAULT_SCAN_POLICY,
    );
    assert_eq!(*tree.listed.borrow(), ["", "work"]);
    assert_eq!(*tree.read.borrow(), ["index.md"]);
    assert!(has(&result, "index.md", "work/Private", LinkKind::Link));
    let ids: Vec<&str> = result.graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["index.md", "work", "work/Private"]);
    assert_eq!(result.graph.nodes[2].kind, NodeKind::Opaque);
}

#[test]
fn stops_at_the_configured_limits() {
    let rules = DEFAULT_SCAN_POLICY
        .replace("max_depth = 32", "max_depth = 1")
        .replace("max_entries = 20000", "max_entries = 2");
    let (tree, result) = run(&[("a/x.md", ""), ("b.md", ""), ("c.md", "")], "", &rules);
    assert_eq!(*tree.listed.borrow(), [""]);
    assert_eq!(result.skipped.over_limit, 2);
    for (from, to) in [
        ("max_depth = 32", "max_depth = 0"),
        ("max_entries = 20000", "max_entries = 100001"),
        ("max_file_bytes = 262144", "max_file_bytes = 1048577"),
    ] {
        assert!(ScanPolicy::from_toml(&DEFAULT_SCAN_POLICY.replace(from, to)).is_err());
    }
}
