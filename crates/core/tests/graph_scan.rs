use std::{cell::RefCell, collections::BTreeMap};

use ads_core::gate::AbsPath;
use ads_core::graph::scan::{
    DEFAULT_SCAN_POLICY, Listed, ListedKind, Listing, MemoryStore, Place, QueueTasks, Scan,
    ScanPolicy, Tree, scan, scan_with_memory, scan_with_tasks,
};
use ads_core::graph::{DEFAULT_POLICY, Edge, EdgeKind, GraphPolicy, LinkKind, NodeKind};

/// Files by path; records what the scan asked for.
#[derive(Default)]
struct Fake {
    files: BTreeMap<&'static str, &'static str>,
    /// Paths listed by name only, as links are, and whether they count as unreadable.
    left_out: BTreeMap<&'static str, bool>,
    unreadable: usize,
    /// Hands over every entry, whatever the limit.
    ignores_limit: bool,
    /// A folder whose listing says that something was left.
    partial: Option<&'static str>,
    listed: RefCell<Vec<String>>,
    read: RefCell<Vec<String>>,
}

impl Tree for Fake {
    fn list(&self, folder: &str, limit: usize) -> Option<Listing> {
        self.listed.borrow_mut().push(folder.to_owned());
        let prefix = match folder {
            "" => String::new(),
            folder => format!("{folder}/"),
        };
        let mut items = BTreeMap::new();
        for path in self.files.keys().filter_map(|p| p.strip_prefix(&prefix)) {
            // `folder/` alone is an empty folder.
            if path.is_empty() {
                continue;
            }
            match path.split_once('/') {
                Some((name, _)) => items.insert(name, ListedKind::Folder),
                None => items.insert(path, ListedKind::File),
            };
        }
        let limit = if self.ignores_limit {
            items.len()
        } else {
            limit
        };
        let more = items.len() > limit || self.partial == Some(folder);
        let entries: Vec<Listed> = items
            .into_iter()
            .take(limit)
            .map(|(name, kind)| Listed {
                name: name.to_owned(),
                kind,
                date: Some(1),
                size: Some(2),
            })
            .collect();
        let left_out: Vec<(String, bool)> = self
            .left_out
            .iter()
            .filter_map(|(path, unreadable)| Some((path.strip_prefix(&prefix)?, *unreadable)))
            .filter(|(name, _)| !name.contains('/'))
            .map(|(name, unreadable)| (name.to_owned(), unreadable))
            .collect();
        Some(Listing {
            examined: entries.len() + left_out.len(),
            entries,
            unreadable: self.unreadable
                + left_out
                    .iter()
                    .filter(|(_, unreadable)| *unreadable)
                    .count(),
            left_out: left_out.into_iter().map(|(name, _)| name).collect(),
            more,
        })
    }

    fn read(&self, path: &str, _: u64) -> Option<String> {
        self.read.borrow_mut().push(path.to_owned());
        self.files.get(path).map(|text| (*text).to_owned())
    }
}

fn abs(path: &str) -> AbsPath {
    AbsPath::parse(path).expect("path")
}

fn run(files: &[(&'static str, &'static str)], opaque: &str, rules: &str) -> (Fake, Scan) {
    run_at("/work/space", &[], files, opaque, rules)
}

fn run_at(
    root: &str,
    profiles: &[&str],
    files: &[(&'static str, &'static str)],
    opaque: &str,
    rules: &str,
) -> (Fake, Scan) {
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
    let profiles: Vec<AbsPath> = profiles.iter().map(|path| abs(path)).collect();
    let place = Place {
        root: &abs(root),
        cli_profiles: &profiles,
    };
    let result = scan(&policy, &rules, place, &tree);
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
    assert_eq!(
        result
            .graph
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .collect::<Vec<_>>(),
        ["a.md"]
    );
    let exported = serde_json::to_value(
        ads_core::graph::to_record_graph_v1(&result.graph).expect("record graph conversion"),
    )
    .expect("record graph JSON");
    let nodes = exported["nodes"].as_array().expect("exported nodes");
    for secret in secrets {
        for node in nodes {
            for field in ["id", "source_path"] {
                assert!(
                    node[field]
                        .as_str()
                        .is_none_or(|value| !value.contains(secret)),
                    "{secret} leaked into exported node field {field}"
                );
            }
        }
    }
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

#[test]
fn applies_the_shared_name_guards() {
    let (tree, result) = run(
        &[
            (".codex/notes.md", ""),
            (".Claude-work/notes.md", ""),
            ("a.md", ""),
            ("second/auth.json", ""),
            ("second/notes.md", ""),
            ("second/sub/more.md", ""),
        ],
        "",
        DEFAULT_SCAN_POLICY,
    );
    // Only its listing tells that `second` is a profile.
    assert_eq!(*tree.listed.borrow(), ["", "second"]);
    assert_eq!(*tree.read.borrow(), ["a.md"]);
    assert_eq!(result.skipped.secrets, 3);
    let ids: Vec<&str> = result.graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["a.md"]);
}

#[test]
fn applies_the_name_guards_to_links_and_unreadable_entries() {
    for unreadable in [false, true] {
        let tree = Fake {
            files: BTreeMap::from([
                ("a.md", ""),
                ("plain/n.md", ""),
                ("second/n.md", ""),
                ("second/sub/more.md", ""),
            ]),
            left_out: BTreeMap::from([("plain/way", unreadable), ("second/Auth.json", unreadable)]),
            ..Fake::default()
        };
        let policy = GraphPolicy::from_toml(DEFAULT_POLICY).expect("policy");
        let rules = ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).expect("scan policy");
        let place = Place {
            root: &abs("/work/space"),
            cli_profiles: &[],
        };
        let result = scan(&policy, &rules, place, &tree);
        assert_eq!(*tree.listed.borrow(), ["", "plain", "second"]);
        assert_eq!(*tree.read.borrow(), ["a.md", "plain/n.md"]);
        let ids: Vec<&str> = result.graph.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["a.md", "plain", "plain/n.md"]);
        assert_eq!(result.skipped.secrets, 1);
        assert_eq!(result.skipped.unreadable, 2 * usize::from(unreadable));
        assert_eq!(result.skipped.over_limit, 0);
    }
}

#[test]
fn stays_out_of_the_configured_profiles() {
    let files = [("a.md", ""), ("tools/main/n.md", ""), ("tools/ok.md", "")];
    let scan_at = |root, profile| run_at(root, &[profile], &files, "", DEFAULT_SCAN_POLICY);

    let (tree, result) = scan_at("/work/space", "/Work/space/Tools/MAIN");
    assert_eq!(*tree.listed.borrow(), ["", "tools"]);
    assert_eq!(*tree.read.borrow(), ["a.md", "tools/ok.md"]);
    assert_eq!(result.skipped.secrets, 1);

    for (root, profile) in [
        ("/work/space", "/work/space"),
        ("/work/space", "/work"),
        ("/work/.codex/space", "/other"),
    ] {
        let (tree, result) = scan_at(root, profile);
        assert!(tree.listed.borrow().is_empty(), "{root} {profile}");
        assert!(tree.read.borrow().is_empty());
        assert_eq!(result.skipped.secrets, 1);
    }
}

#[test]
fn lists_no_folder_once_the_entry_budget_is_spent() {
    let rules =
        |max| DEFAULT_SCAN_POLICY.replace("max_entries = 20000", &format!("max_entries = {max}"));
    let files = [("a/x.md", ""), ("a/y.md", ""), ("b/z.md", ""), ("c.md", "")];

    // `a` is already queued when the only entry is spent on it.
    let (tree, result) = run(&files, "", &rules(1));
    assert_eq!(*tree.listed.borrow(), [""]);
    assert_eq!(result.skipped.over_limit, 2);

    // The root takes three, `a` gets the last one and `b` none.
    let (tree, result) = run(&files, "", &rules(4));
    assert_eq!(*tree.listed.borrow(), ["", "a"]);
    assert_eq!(result.skipped.over_limit, 2);
    let ids: Vec<&str> = result.graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["c.md", "a", "a/x.md"]);
    // Nothing of a folder seen only in part is opened.
    assert_eq!(*tree.read.borrow(), ["c.md"]);

    let (_, result) = run(&files, "", &rules(6));
    assert_eq!(result.skipped.over_limit, 0);
}

#[test]
fn a_folder_listed_in_part_is_judged_whole_and_not_entered() {
    let policy = GraphPolicy::from_toml(DEFAULT_POLICY).expect("policy");
    let place = Place {
        root: &abs("/work/space"),
        cli_profiles: &[],
    };
    let ids = |result: &Scan| -> Vec<String> {
        result.graph.nodes.iter().map(|n| n.id.clone()).collect()
    };

    // The name that gives the profile away comes after the budget.
    let tree = Fake {
        files: BTreeMap::from([("a/a.md", ""), ("a/auth.json", "")]),
        ignores_limit: true,
        ..Fake::default()
    };
    let rules = DEFAULT_SCAN_POLICY.replace("max_entries = 20000", "max_entries = 2");
    let rules = ScanPolicy::from_toml(&rules).expect("scan policy");
    let result = scan(&policy, &rules, place, &tree);
    assert!(ids(&result).is_empty(), "{:?}", ids(&result));
    assert_eq!((result.skipped.secrets, result.skipped.over_limit), (1, 1));

    // Budget is left, but the part of `a` not listed could tell what `a` is.
    let tree = Fake {
        files: BTreeMap::from([("a/sub/y.md", ""), ("a/x.md", ""), ("b.md", "")]),
        partial: Some("a"),
        ..Fake::default()
    };
    let rules = ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).expect("scan policy");
    let result = scan(&policy, &rules, place, &tree);
    assert_eq!(*tree.listed.borrow(), ["", "a"]);
    assert_eq!(*tree.read.borrow(), ["b.md"]);
    assert_eq!(ids(&result), ["b.md", "a", "a/x.md"]);
    assert_eq!(result.skipped.over_limit, 2);
}

#[test]
fn counts_the_citations_over_the_limit_of_each_file() {
    let tree = Fake {
        files: BTreeMap::from([("a.md", "`b.md` `c.md` [b](b.md)"), ("b.md", "`a.md`")]),
        ..Fake::default()
    };
    let policy = DEFAULT_POLICY.replace("_per_entry = 200", "_per_entry = 1");
    let policy = GraphPolicy::from_toml(&policy).expect("policy");
    let rules = ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).expect("scan policy");
    let place = Place {
        root: &abs("/work/space"),
        cli_profiles: &[],
    };
    let result = scan(&policy, &rules, place, &tree);
    assert_eq!(result.graph.omitted.references_over_entry_limit, 2);
    assert_eq!(result.graph.edges.len(), 2);
}

#[test]
fn every_way_to_load_the_scan_policy_checks_the_same_bounds() {
    for (from, to, valid) in [
        ("max_depth = 32", "max_depth = 0", false),
        ("max_depth = 32", "max_depth = 1", true),
        ("max_depth = 32", "max_depth = 64", true),
        ("max_depth = 32", "max_depth = 65", false),
        ("max_entries = 20000", "max_entries = 0", false),
        ("max_entries = 20000", "max_entries = 100000", true),
        ("max_entries = 20000", "max_entries = 100001", false),
        ("max_file_bytes = 262144", "max_file_bytes = 0", true),
        ("max_file_bytes = 262144", "max_file_bytes = 1048576", true),
        ("max_file_bytes = 262144", "max_file_bytes = 1048577", false),
        ("secret_markers = []", "secret_markers = [\"\"]", false),
    ] {
        let input = DEFAULT_SCAN_POLICY.replace(from, to);
        assert_ne!(input, DEFAULT_SCAN_POLICY);
        assert_eq!(ScanPolicy::from_toml(&input).is_ok(), valid, "{to}");
        assert_eq!(toml::from_str::<ScanPolicy>(&input).is_ok(), valid, "{to}");
    }
}

/// The links out of `index.md`, which has `text`, to the files `targets`.
fn linked(text: &'static str, targets: &[&'static str]) -> Vec<&'static str> {
    let mut files = vec![("index.md", text)];
    files.extend(targets.iter().map(|target| (*target, "")));
    let (_, result) = run(&files, "", DEFAULT_SCAN_POLICY);
    let mut targets = targets.to_vec();
    targets.retain(|target| has(&result, "index.md", target, LinkKind::Link));
    targets
}

#[test]
fn a_code_block_ends_only_at_its_own_kind_of_fence() {
    let all = ["in.md", "out.md"];
    for text in [
        "~~~\n[a](in.md)\n~~~\n[a](out.md)",
        "~~~ md `x`\n```\n[a](in.md)\n~~~\n[a](out.md)",
        "````md\n```\n[a](in.md)\n```\n[a](in.md)\n````\n[a](out.md)",
        "```\n~~~\n[a](in.md)\n``` x\n[a](in.md)\n`````  \n[a](out.md)",
        // Not a fence: the text after the backticks has another one.
        "```x``` y\n[a](out.md)",
        "~~\n[a](out.md)",
    ] {
        assert_eq!(linked(text, &all), ["out.md"], "{text}");
    }
}

#[test]
fn code_blocks_inside_lists_and_quotes_are_examples() {
    let all = ["in.md", "out.md"];
    for text in [
        "- ```\n  [a](in.md)\n  ```\n[a](out.md)",
        "* ```md\n\n  [a](in.md)\n  ```\n* [a](out.md)",
        "+ ~~~\n  [a](in.md)\n  ~~~\n+ [a](out.md)",
        "1. ```\n   [a](in.md)\n   ```\n2. [a](out.md)",
        "10) ```\n    [a](in.md)\n    ```\n[a](out.md)",
        "-\t```\n\t[a](in.md)\n\t```\n[a](out.md)",
        "> ```\n> [a](in.md)\n> ```\n> [a](out.md)",
        ">```\n>[a](in.md)\n>```\n[a](out.md)",
        "> - ```\n>   [a](in.md)\n>   ```\n> [a](out.md)",
        "- a\n  - > ```\n    > [a](in.md)\n    > ```\n  - [a](out.md)",
        "> > 1) ```\n>>    [a](in.md)\n> >    ```\n[a](out.md)",
        // A marker inside the block is part of the example.
        "- ```\n  - ```\n  [a](in.md)\n  ```\n[a](out.md)",
        "```\n> ```\n- ```\n[a](in.md)\n```\n[a](out.md)",
        // The block ends with the item or the quote that holds it.
        "- ```\n  [a](in.md)\n- [a](out.md)",
        "> ```\n> [a](in.md)\n\n[a](out.md)",
        "- ```\n  [a](in.md)\n- ```\n  [a](in.md)\n  ```\n[a](out.md)",
        // Not a list item, or code by its indentation: no block opens.
        "-```\n[a](out.md)",
        "-      ```\n[a](out.md)",
    ] {
        assert_eq!(linked(text, &all), ["out.md"], "{text}");
    }
}

#[test]
fn a_mark_has_at_most_three_spaces_before_it() {
    let all = ["in.md", "out.md"];
    for text in [
        "   ```\n[a](in.md)\n   ```\n[a](out.md)",
        // Four spaces neither open a block nor close one.
        "    ```\n[a](out.md)",
        "\t```\n[a](out.md)",
        "```\n    ```\n[a](in.md)\n```\n[a](out.md)",
        "    - ```\n      [a](out.md)",
        "    > ```\n    > [a](out.md)",
        ">     ```\n> [a](out.md)",
        "> ```\n    > [a](out.md)",
        // The spaces count from the item that holds the line, even an earlier one.
        "- a\n\n  - b\n\n    ```\n    [a](in.md)\n    ```\n    [a](out.md)",
        "10. a\n\n    ```\n    [a](in.md)\n    ```\n[a](out.md)",
        "- a\n    - ```\n      [a](in.md)\n      ```\n[a](out.md)",
        "> 1. a\n>\n>     ```\n>     [a](in.md)\n>     ```\n> [a](out.md)",
        "- a\n\nb\n\n    ```\n[a](out.md)",
        "- a\n\n      ```\n  [a](out.md)",
    ] {
        assert_eq!(linked(text, &all), ["out.md"], "{text}");
    }
}

#[test]
fn a_code_span_closes_with_as_many_backticks_as_it_opened() {
    let all = ["in.md", "out.md"];
    for text in [
        "a ` b [a](out.md)",
        "`` a ` [a](in.md) `` [a](out.md)",
        "` a `` [a](in.md) ` [a](out.md)",
        "a ``` b `x` [a](out.md) `",
        "`x` ` [a](out.md)",
        "`` ` [a](out.md)",
    ] {
        assert_eq!(linked(text, &all), ["out.md"], "{text}");
    }
    let (_, result) = run(
        &[("index.md", "``docs/a.md`` ` `b.md``"), ("docs/a.md", "")],
        "",
        DEFAULT_SCAN_POLICY,
    );
    assert!(has(&result, "index.md", "docs/a.md", LinkKind::Path));
    assert_eq!(result.graph.omitted.unresolved_references, 0);
}

#[test]
fn links_accept_balanced_and_escaped_parentheses() {
    let all = ["plan(v2).md", "half(.md", "z.md"];
    for (text, found) in [
        ("[a](plan(v2).md) ([b](z.md))", vec!["plan(v2).md", "z.md"]),
        ("[a](plan\\(v2\\).md#top)", vec!["plan(v2).md"]),
        ("[a](half\\(.md) [b](z.md)", vec!["half(.md", "z.md"]),
        ("[a](<half(.md> \"t\")", vec!["half(.md"]),
        (
            "[a](plan(v2).md \"t :)\") [b](z.md 't')",
            vec!["plan(v2).md", "z.md"],
        ),
        // Not links, and the ones after them still are.
        ("[a](half(.md [b](z.md)", vec!["z.md"]),
        ("[a](z.md", vec![]),
    ] {
        assert_eq!(linked(text, &all), found, "{text}");
    }
}

#[test]
fn empty_folders_are_in_the_graph() {
    let files = [
        ("a.md", "[e](docs/empty)"),
        ("docs/empty/", ""),
        ("docs/.ssh/", ""),
        ("work/b.md", ""),
    ];
    let (_, result) = run(&files, "", DEFAULT_SCAN_POLICY);
    let ids: Vec<&str> = result.graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["a.md", "docs", "work", "work/b.md", "docs/empty"]);
    let empty = &result.graph.nodes[4];
    assert_eq!((empty.kind, empty.date), (NodeKind::Folder, None));
    assert!(has(&result, "a.md", "docs/empty", LinkKind::Link));
    assert_eq!(result.graph.omitted, Default::default());
}

#[test]
fn counts_the_entries_a_listing_could_not_read() {
    let tree = Fake {
        files: BTreeMap::from([("a.md", "")]),
        unreadable: 2,
        ..Fake::default()
    };
    let policy = GraphPolicy::from_toml(DEFAULT_POLICY).expect("policy");
    let rules = ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).expect("scan policy");
    let place = Place {
        root: &abs("/work/space"),
        cli_profiles: &[],
    };
    assert_eq!(scan(&policy, &rules, place, &tree).skipped.unreadable, 2);
}

fn with_memory(
    files: &[(&'static str, &'static str)],
    pages: &[(&'static str, &'static str)],
    opaque: &str,
) -> (Fake, Scan) {
    let fake = |files: &[(&'static str, &'static str)]| Fake {
        files: files.iter().copied().collect(),
        ..Fake::default()
    };
    let (tree, store) = (fake(files), fake(pages));
    let policy = DEFAULT_POLICY.replace(
        "opaque_folders = []",
        &format!("opaque_folders = [{opaque}]"),
    );
    let policy = GraphPolicy::from_toml(&policy).expect("policy");
    let rules = ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).expect("scan policy");
    let (root, memory_root) = (abs("/work/space"), abs("/work/memory"));
    let place = |root| Place {
        root,
        cli_profiles: &[],
    };
    let memory = MemoryStore {
        place: place(&memory_root),
        tree: &store,
    };
    let result = scan_with_memory(&policy, &rules, place(&root), &tree, Some(memory));
    (store, result)
}

fn memory_edges(result: &Scan) -> Vec<(&str, &str)> {
    let nodes = &result.graph.nodes;
    let mut edges: Vec<_> = result
        .graph
        .edges
        .iter()
        .filter(|edge| nodes[edge.from].kind == NodeKind::Memory)
        .map(|edge| (nodes[edge.from].id.as_str(), nodes[edge.to].id.as_str()))
        .collect();
    edges.sort();
    edges
}

#[test]
fn links_memory_pages_by_path_file_stem_and_front_matter_name() {
    let (_, result) = with_memory(
        &[("plan.md", "[[index]]")],
        &[
            (
                "index.md",
                "[a](notes/a.md) [[b|the b page]] [[deploy-steps#last]] `plan.md` `[[c]]`",
            ),
            ("notes/a.md", "[up](../index.md) [[missing]]"),
            ("b.md", "text"),
            ("c.md", "text"),
            ("d.md", "---\nname: \"deploy-steps\"\n---\ntext"),
            ("image.png", ""),
        ],
        "",
    );
    assert_eq!(
        memory_edges(&result),
        [
            ("index.md", "b.md"),
            ("index.md", "d.md"),
            ("index.md", "notes/a.md"),
            ("index.md", "plan.md"),
            ("notes/a.md", "index.md"),
        ]
    );
    // `[[index]]` in a workspace file is plain text, and only pages are nodes.
    assert_eq!(result.graph.nodes.len(), 6);
    assert_eq!(result.graph.omitted.unresolved_references, 1);
}

#[test]
fn a_name_of_two_memory_pages_links_to_neither() {
    let (_, result) = with_memory(
        &[],
        &[
            ("index.md", "[[note]]"),
            ("one/note.md", "text"),
            ("two/note.md", "text"),
        ],
        "",
    );
    assert!(memory_edges(&result).is_empty());
    assert_eq!(result.graph.omitted.unresolved_references, 1);
}

#[test]
fn an_ambiguous_name_does_not_fall_back_to_a_page_path() {
    let (_, result) = with_memory(
        &[],
        &[
            ("index.md", "[[note.md]]"),
            ("note.md", "---\nname: note.md\n---\ntext"),
            ("other.md", "---\nname: note.md\n---\ntext"),
        ],
        "",
    );
    assert!(memory_edges(&result).is_empty());
    assert_eq!(result.graph.omitted.unresolved_references, 1);
}

#[test]
fn a_name_needs_closed_front_matter() {
    let (_, result) = with_memory(
        &[],
        &[
            ("index.md", "[[release]]"),
            ("page.md", "---\n# Body\nname: release\ntext"),
        ],
        "",
    );
    assert!(memory_edges(&result).is_empty());
    assert_eq!(result.graph.omitted.unresolved_references, 1);
}

#[test]
fn memory_pages_follow_the_secret_rules_but_not_the_opaque_folders() {
    let (store, result) = with_memory(
        &[],
        &[("token.md", "text"), ("private/page.md", "[[token]]")],
        "\"private\"",
    );
    assert_eq!(*store.read.borrow(), ["private/page.md"]);
    assert_eq!(result.graph.nodes.len(), 1);
    assert_eq!(result.graph.nodes[0].kind, NodeKind::Memory);
    assert_eq!(result.skipped.secrets, 1);
}

#[test]
fn adds_queue_tasks_dated_by_creation_with_the_citations_of_their_titles() {
    let tree = Fake {
        files: BTreeMap::from([("docs/plan.md", "text")]),
        ..Fake::default()
    };
    let root = abs("/work");
    let place = Place {
        root: &root,
        cli_profiles: &[],
    };
    let task = |id: &str, title: serde_json::Value| {
        serde_json::json!({
            "version": 3,
            "id": id,
            "queue_id": "queue-01",
            "origin": { "kind": "manual", "request_id": id },
            "title": title,
            "workspace_alias": "docs",
            "tool": null,
            "state": "queued",
            "attempts": 0,
            "attempt_limit": 1,
            "created_at": "1970-01-02T00:00:00Z",
            "updated_at": "1970-01-03T00:00:00Z"
        })
    };
    let records = serde_json::json!([
        task("task-01", "Review `docs/plan.md` and owner/repo#7".into()),
        task("task-02", serde_json::Value::Null),
    ]);
    let tasks = QueueTasks::from_json(&records.to_string()).expect("records");
    let policy = GraphPolicy::from_toml(DEFAULT_POLICY).expect("policy");
    let rules = ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).expect("rules");
    let result = scan_with_tasks(&policy, &rules, place, &tree, None, &tasks);

    let nodes = &result.graph.nodes;
    let found: Vec<_> = nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Task)
        .map(|node| (node.id.as_str(), node.date, node.source_path.is_none()))
        .collect();
    assert_eq!(
        found,
        [
            ("task-01", Some(86_400), true),
            ("task-02", Some(86_400), true)
        ]
    );
    assert!(has(&result, "task-01", "docs/plan.md", LinkKind::Path));
    assert!(has(&result, "task-01", "owner/repo#7", LinkKind::Github));
}
