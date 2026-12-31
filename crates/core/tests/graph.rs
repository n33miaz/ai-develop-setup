use ads_core::graph::{
    DEFAULT_POLICY, Edge, EdgeKind, Entry, FileKind, Graph, GraphPolicy, LinkKind, NodeKind,
    Omitted, Reference, Source, Target, build, to_record_graph_v1,
};

fn policy(nodes: usize, edges: usize, references: usize, opaque: &str) -> GraphPolicy {
    GraphPolicy::from_toml(&format!(
        "[limits]\nmax_nodes = {nodes}\nmax_edges = {edges}\n\
         max_references_per_entry = {references}\nmax_id_bytes = 64\n\
         [scope]\nopaque_folders = [{opaque}]\n"
    ))
    .expect("valid policy")
}

fn open() -> GraphPolicy {
    policy(100, 100, 20, "")
}

fn entry<'a>(source: Source<'a>, references: &'a [Reference<'a>]) -> Entry<'a> {
    Entry {
        source,
        date: Some(1_700_000_000),
        size: Some(42),
        references,
    }
}

fn file<'a>(path: &'a str, references: &'a [Reference<'a>]) -> Entry<'a> {
    entry(
        Source::File {
            path,
            kind: FileKind::File,
        },
        references,
    )
}

fn to(kind: LinkKind, target: Target<'_>) -> Reference<'_> {
    Reference { kind, target }
}

fn position(graph: &Graph, id: &str) -> usize {
    graph
        .nodes
        .iter()
        .position(|node| node.id == id)
        .unwrap_or_else(|| panic!("no node {id}"))
}

fn has_edge(graph: &Graph, from: &str, to: &str, kind: EdgeKind) -> bool {
    graph.edges.contains(&Edge {
        from: position(graph, from),
        to: position(graph, to),
        kind,
    })
}

#[test]
fn exports_valid_graph_in_deterministic_contract_order() {
    use ads_contracts::generated::record_graph_v1::{
        RecordGraphV1, RecordGraphV1EdgesItemKind, RecordGraphV1NodesItemKind,
    };

    let reference = [to(LinkKind::Path, Target::File("z.md"))];
    let graph = build(&open(), &[file("z.md", &[]), file("a.md", &reference)]);
    let document = to_record_graph_v1(&graph).expect("contract conversion");
    let json = serde_json::to_string(&document).expect("contract JSON");
    let decoded: RecordGraphV1 = serde_json::from_str(&json).expect("schema invariants");

    assert_eq!(decoded, document);
    assert_eq!(
        document
            .nodes
            .as_slice()
            .iter()
            .map(|node| node.id.as_str())
            .collect::<Vec<_>>(),
        ["a.md", "z.md"]
    );
    assert_eq!(
        document.nodes.as_slice()[0].kind,
        RecordGraphV1NodesItemKind::File
    );
    assert_eq!(
        document.edges.as_slice()[0].kind,
        RecordGraphV1EdgesItemKind::Path
    );
    assert_eq!(document.edges.as_slice()[0].from.get(), 0);
    assert_eq!(document.edges.as_slice()[0].to.get(), 1);
    assert_eq!(
        document,
        to_record_graph_v1(&graph).expect("repeat conversion")
    );
}

#[test]
fn exported_opaque_folder_has_no_children_or_leaked_paths() {
    let graph = build(
        &policy(100, 100, 20, "\"work/private\""),
        &[
            file("work/private/deep/secret.md", &[]),
            file("work/open.md", &[]),
        ],
    );
    let json = serde_json::to_string(&to_record_graph_v1(&graph).expect("contract conversion"))
        .expect("contract JSON");

    assert!(json.contains("work/private"));
    assert!(!json.contains("deep"));
    assert!(!json.contains("secret.md"));
    let decoded: serde_json::Value = serde_json::from_str(&json).expect("JSON");
    let nodes = decoded["nodes"].as_array().expect("nodes");
    let opaque = nodes
        .iter()
        .find(|node| node["kind"] == "opaque")
        .expect("opaque node");
    assert_eq!(opaque["source_path"], "work/private");
    assert!(opaque.get("date").is_none());
    assert!(opaque.get("size").is_none());
}

#[test]
fn default_policy_is_valid() {
    GraphPolicy::from_toml(DEFAULT_POLICY).expect("default policy");
}

#[test]
fn policy_refuses_bad_values() {
    for (from, to) in [
        ("max_nodes = 5000", "max_nodes = 0"),
        ("max_nodes = 5000", "max_nodes = 20001"),
        ("max_edges = 20000", "max_edges = 100001"),
        ("max_id_bytes = 1024", "max_id_bytes = 15"),
        ("opaque_folders = []", "opaque_folders = [\"../other\"]"),
        ("opaque_folders = []", "opaque_folders = [\"/abs\"]"),
        ("opaque_folders = []", "opaque_folders = [\"PRIVAT~1\"]"),
        ("[scope]", "[scope]\nextra = 1"),
    ] {
        let text = DEFAULT_POLICY.replace(from, to);
        assert_ne!(text, DEFAULT_POLICY, "{from}");
        assert!(GraphPolicy::from_toml(&text).is_err(), "{to}");
    }
}

#[test]
fn builds_nodes_and_typed_edges_from_the_three_sources() {
    let report = [
        to(LinkKind::Link, Target::File("notes/plan.md")),
        to(LinkKind::Mentions, Target::Memory("topics/layout.md")),
        to(LinkKind::Github, Target::Github("Owner/Repo#7")),
    ];
    let page = [
        to(LinkKind::Name, Target::FileName("plan.md")),
        to(LinkKind::Github, Target::Github("owner/repo#7")),
    ];
    let task = [to(LinkKind::Path, Target::File("reports"))];
    let plan = [to(LinkKind::Task, Target::Task("t1"))];
    let graph = build(
        &open(),
        &[
            entry(
                Source::File {
                    path: "reports\\a.md",
                    kind: FileKind::Report,
                },
                &report,
            ),
            file("notes/plan.md", &plan),
            entry(
                Source::Memory {
                    path: "topics/layout.md",
                },
                &page,
            ),
            entry(
                Source::Task {
                    id: "t1",
                    path: Some("notes/queue.md"),
                },
                &task,
            ),
        ],
    );

    assert_eq!(graph.omitted, Omitted::default());
    let kinds: Vec<_> = graph
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("reports", NodeKind::Folder),
            ("reports/a.md", NodeKind::Report),
            ("notes", NodeKind::Folder),
            ("notes/plan.md", NodeKind::File),
            ("topics/layout.md", NodeKind::Memory),
            ("t1", NodeKind::Task),
            ("owner/repo#7", NodeKind::Github),
        ]
    );
    let report = &graph.nodes[position(&graph, "reports/a.md")];
    assert_eq!(report.source_path.as_deref(), Some("reports/a.md"));
    assert_eq!((report.date, report.size), (Some(1_700_000_000), Some(42)));
    assert_eq!(
        graph.nodes[position(&graph, "t1")].source_path.as_deref(),
        Some("notes/queue.md")
    );
    for (from, target, kind) in [
        ("reports/a.md", "notes/plan.md", LinkKind::Link),
        ("reports/a.md", "topics/layout.md", LinkKind::Mentions),
        ("reports/a.md", "owner/repo#7", LinkKind::Github),
        ("topics/layout.md", "notes/plan.md", LinkKind::Name),
        ("topics/layout.md", "owner/repo#7", LinkKind::Github),
        ("t1", "reports", LinkKind::Path),
        ("notes/plan.md", "t1", LinkKind::Task),
    ] {
        assert!(
            has_edge(&graph, from, target, EdgeKind::Reference(kind)),
            "{from} -> {target}"
        );
    }
    assert!(has_edge(
        &graph,
        "reports",
        "reports/a.md",
        EdgeKind::Contains
    ));
    assert!(has_edge(
        &graph,
        "notes",
        "notes/plan.md",
        EdgeKind::Contains
    ));
    assert_eq!(graph.edges.len(), 9);
}

#[test]
fn counts_references_that_cannot_be_resolved() {
    let references = [
        to(LinkKind::Name, Target::FileName("same.md")),
        to(LinkKind::Link, Target::File("missing.md")),
        to(LinkKind::Task, Target::Task("none")),
        to(LinkKind::Github, Target::Github("owner/repo#x")),
        to(LinkKind::Github, Target::Github("repo#1")),
        to(LinkKind::Github, Target::Github("./repo#1")),
        to(LinkKind::Github, Target::Github("../repo#1")),
        to(LinkKind::Github, Target::Github("owner/.#1")),
        to(LinkKind::Github, Target::Github("owner/..#1")),
        to(LinkKind::Github, Target::Github("owner/repo#0")),
        to(LinkKind::Github, Target::Github("owner/repo#07")),
        to(LinkKind::Github, Target::Github("owner/.github#10")),
        to(LinkKind::Link, Target::File("c.md")),
        to(LinkKind::Link, Target::File("a/same.md")),
        to(LinkKind::Link, Target::File("a/same.md")),
    ];
    let graph = build(
        &open(),
        &[
            file("c.md", &references),
            file("a/same.md", &[]),
            file("b/same.md", &[]),
        ],
    );

    assert_eq!(graph.omitted.unresolved_references, 11);
    let links = graph
        .edges
        .iter()
        .filter(|edge| edge.kind != EdgeKind::Contains)
        .count();
    assert_eq!(links, 2, "self links and repeats are not edges");
}

#[test]
fn skips_invalid_and_duplicate_entries() {
    let long = "x".repeat(65);
    let mut entries: Vec<_> = [
        "",
        "/etc/a",
        "C:/a",
        "a/../b",
        "./a",
        "a//b",
        "a/b.",
        "a /b",
        "a\nb",
        long.as_str(),
    ]
    .into_iter()
    .map(|path| file(path, &[]))
    .collect();
    entries.push(file("keep.md", &[]));
    entries.push(file("keep.md", &[]));
    entries.push(entry(
        Source::File {
            path: "keep.md",
            kind: FileKind::Report,
        },
        &[],
    ));
    entries.push(file("keep.md/child", &[]));
    entries.push(file("docs/a.md", &[]));
    entries.push(file("docs", &[]));
    entries.push(entry(Source::Task { id: "", path: None }, &[]));
    let graph = build(&open(), &entries);

    assert_eq!(graph.nodes.len(), 3);
    assert_eq!(graph.omitted.invalid_entries, 13);
    assert_eq!(graph.omitted.duplicate_entries, 2);
}

#[test]
fn collapses_folders_outside_the_scope() {
    let hidden_links = [to(LinkKind::Github, Target::Github("owner/repo#1"))];
    let links = [
        to(LinkKind::Path, Target::File("work/private/deep/one.md")),
        to(LinkKind::Name, Target::FileName("two.md")),
    ];
    let graph = build(
        &policy(100, 100, 20, "\"Work/Private\""),
        &[
            file("work/private/deep/one.md", &hidden_links),
            file("WORK/Private/two.md", &[]),
            file("work\\private\\three.md", &[]),
            file("work/open.md", &links),
            entry(
                Source::Task {
                    id: "t1",
                    path: Some("work/private/queue.md"),
                },
                &[],
            ),
        ],
    );

    assert_eq!(graph.omitted.hidden_entries, 4);
    assert_eq!(graph.omitted.unresolved_references, 1);
    for node in &graph.nodes {
        for name in ["deep", "one.md", "two.md", "three.md", "queue.md"] {
            assert!(!format!("{node:?}").contains(name), "{name} leaked");
        }
    }
    assert!(!graph.nodes.iter().any(|node| node.kind == NodeKind::Github));
    let opaque = &graph.nodes[position(&graph, "work/private")];
    assert_eq!(opaque.kind, NodeKind::Opaque);
    assert_eq!((opaque.date, opaque.size), (None, None));
    assert!(has_edge(
        &graph,
        "work/open.md",
        "work/private",
        EdgeKind::Reference(LinkKind::Path)
    ));
    let from_opaque = position(&graph, "work/private");
    assert!(!graph.edges.iter().any(|edge| edge.from == from_opaque));
}

/// `ΑΣ` and `ασ` are equal in upper case only: `ΑΣ` ends in a final sigma in lower case.
#[test]
fn hides_folders_equal_only_in_upper_case() {
    for (configured, supplied) in [("ΑΣ", "ασ"), ("ασ", "ΑΣ")] {
        let path = format!("{supplied}/secret.md");
        let hidden_links = [to(LinkKind::Github, Target::Github("owner/repo#1"))];
        let graph = build(
            &policy(100, 100, 20, &format!("\"{configured}\"")),
            &[
                file(&path, &hidden_links),
                entry(
                    Source::Task {
                        id: "t1",
                        path: Some(&path),
                    },
                    &hidden_links,
                ),
            ],
        );

        let nodes: Vec<_> = graph
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node.kind, node.date, node.size))
            .collect();
        assert_eq!(nodes, [(supplied, NodeKind::Opaque, None, None)]);
        assert!(graph.edges.is_empty());
        assert_eq!(graph.omitted.hidden_entries, 2);
    }
}

/// The Kelvin sign equals `K` in lower case only, and `ασ` equals `ΑΣ` in upper case only.
#[test]
fn hides_folders_whose_parts_match_in_different_cases() {
    let graph = build(
        &policy(100, 100, 20, "\"K/ΑΣ\""),
        &[file("\u{212A}/ασ/secret.md", &[])],
    );

    let kinds: Vec<_> = graph.nodes.iter().map(|node| node.kind).collect();
    assert_eq!(kinds, [NodeKind::Folder, NodeKind::Opaque]);
    assert_eq!(graph.omitted.hidden_entries, 1);
}

#[test]
fn spellings_of_an_opaque_folder_share_one_node() {
    let links = [
        to(LinkKind::Path, Target::File("ασ/one.md")),
        to(LinkKind::Link, Target::File("ΑΣ/two.md")),
    ];
    let graph = build(
        &policy(100, 100, 20, "\"ΑΣ\""),
        &[
            file("ΑΣ/one.md", &[]),
            file("ασ/two.md", &[]),
            file("open.md", &links),
        ],
    );

    let ids: Vec<_> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids, ["ΑΣ", "open.md"]);
    for kind in [LinkKind::Path, LinkKind::Link] {
        assert!(has_edge(&graph, "open.md", "ΑΣ", EdgeKind::Reference(kind)));
    }
    assert_eq!(
        graph.omitted,
        Omitted {
            hidden_entries: 2,
            ..Omitted::default()
        }
    );
}

/// Known limit, the same as in the gate: names are compared without Unicode normalization.
#[test]
fn composed_and_decomposed_accents_are_different_folders() {
    let graph = build(
        &policy(100, 100, 20, "\"caf\u{e9}\""),
        &[file("caf\u{e9}/a.md", &[]), file("cafe\u{301}/b.md", &[])],
    );

    assert_eq!(graph.omitted.hidden_entries, 1);
    let ids: Vec<_> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids, ["caf\u{e9}", "cafe\u{301}", "cafe\u{301}/b.md"]);
}

#[test]
fn hides_tasks_recorded_in_opaque_folders() {
    let from_task = [to(LinkKind::Github, Target::Github("owner/repo#1"))];
    let to_task = [to(LinkKind::Task, Target::Task("t1"))];
    let graph = build(
        &policy(100, 100, 20, "\"private\""),
        &[
            entry(
                Source::Task {
                    id: "t1",
                    path: Some("Private\\queue.md"),
                },
                &from_task,
            ),
            file("open.md", &to_task),
        ],
    );

    let ids: Vec<_> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids, ["open.md"]);
    assert!(graph.edges.is_empty());
    assert_eq!(
        graph.omitted,
        Omitted {
            hidden_entries: 1,
            unresolved_references: 1,
            ..Omitted::default()
        }
    );
}

#[test]
fn refuses_tasks_whose_path_cannot_be_checked_against_the_scope() {
    let links = [to(LinkKind::Github, Target::Github("owner/repo#1"))];
    let paths = [
        "",
        "/ws/private/a.md",
        "C:/ws/private/a.md",
        "x/../private/a.md",
    ];
    let entries: Vec<_> = paths
        .into_iter()
        .map(|path| {
            entry(
                Source::Task {
                    id: "t1",
                    path: Some(path),
                },
                &links,
            )
        })
        .collect();
    let graph = build(&policy(100, 100, 20, "\"private\""), &entries);

    assert!(graph.nodes.is_empty(), "{:?}", graph.nodes);
    assert_eq!(graph.omitted.invalid_entries, paths.len());
}

#[test]
fn refuses_short_names_that_could_alias_an_opaque_folder() {
    let aliases = [
        "PRIVAT~1",
        "PRIVAT~1/secret.md",
        "privat~12\\secret.md",
        "work/PRIVAT~1.OLD/secret.md",
    ];
    let links = aliases.map(|path| to(LinkKind::Path, Target::File(path)));
    let mut entries = vec![file("open.md", &links)];
    for path in aliases {
        entries.push(file(path, &[]));
        entries.push(entry(
            Source::Task {
                id: "t1",
                path: Some(path),
            },
            &[],
        ));
    }
    let graph = build(&policy(100, 100, 20, "\"private-notes\""), &entries);

    let ids: Vec<_> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids, ["open.md"]);
    assert_eq!(
        graph.omitted,
        Omitted {
            invalid_entries: 2 * aliases.len(),
            unresolved_references: aliases.len(),
            ..Omitted::default()
        }
    );
}

#[test]
fn keeps_names_with_a_tilde_that_are_not_short_names() {
    let paths = ["draft~.md", "a~b/one.md", "v~1x.md"];
    let graph = build(&open(), &paths.map(|path| file(path, &[])));

    assert_eq!(graph.omitted, Omitted::default());
    for path in paths {
        position(&graph, path);
    }
}

#[test]
fn node_limit_adds_a_file_with_its_folders_or_not_at_all() {
    let links = [to(LinkKind::Github, Target::Github("owner/repo#1"))];
    let graph = build(
        &policy(2, 100, 20, ""),
        &[
            file("a.md", &links),
            file("deep/er/b.md", &[]),
            file("c.md", &[]),
            file("d.md", &[]),
        ],
    );

    let ids: Vec<_> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids, ["a.md", "c.md"]);
    assert_eq!(graph.omitted.entries_over_node_limit, 2);
    assert_eq!(graph.omitted.references_over_node_limit, 1);
    assert!(graph.edges.is_empty());
}

#[test]
fn edge_and_reference_limits_are_counted() {
    let links = [
        to(LinkKind::Link, Target::File("d/b.md")),
        to(LinkKind::Github, Target::Github("owner/repo#1")),
        to(LinkKind::Link, Target::File("d/c.md")),
    ];
    let graph = build(
        &policy(100, 2, 2, ""),
        &[
            file("d/a.md", &links),
            file("d/b.md", &[]),
            file("d/c.md", &[]),
        ],
    );

    assert_eq!(graph.edges.len(), 2);
    assert_eq!(graph.omitted.edges_over_limit, 3);
    assert_eq!(graph.omitted.references_over_entry_limit, 1);
    assert!(!graph.nodes.iter().any(|node| node.kind == NodeKind::Github));
}

#[test]
fn every_way_to_load_the_policy_checks_the_opaque_folders() {
    for (folders, valid) in [("'work\\private'", true), ("'../private'", false)] {
        let input = DEFAULT_POLICY.replace(
            "opaque_folders = []",
            &format!("opaque_folders = [{folders}]"),
        );
        let direct = toml::from_str::<GraphPolicy>(&input);
        assert_eq!(GraphPolicy::from_toml(&input).is_ok(), valid);
        assert_eq!(direct.is_ok(), valid);
        if let Ok(policy) = direct {
            let graph = build(&policy, &[file("work/private/a.md", &[])]);
            assert_eq!(graph.omitted.hidden_entries, 1);
        }
    }
}

#[test]
fn a_folder_entry_joins_the_folder_its_files_imply() {
    let folder = |path| entry(Source::Folder { path }, &[]);
    let entries = [
        file("a/b.md", &[]),
        folder("a"),
        folder("c/d"),
        folder("a/b.md"),
        folder("../e"),
    ];
    let graph = build(&open(), &entries);
    let ids: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["a", "a/b.md", "c", "c/d"]);
    assert!(has_edge(&graph, "c", "c/d", EdgeKind::Contains));
    assert_eq!(graph.nodes[3].kind, NodeKind::Folder);
    assert_eq!(graph.omitted.duplicate_entries, 0);
    assert_eq!(graph.omitted.invalid_entries, 2);
}

#[test]
fn entries_of_one_folder_share_its_reference_limit() {
    let links = ["b.md", "c.md", "d.md"].map(|path| to(LinkKind::Link, Target::File(path)));
    let folder = |links| entry(Source::Folder { path: "a" }, links);
    let graph = build(
        &policy(100, 100, 2, ""),
        &[
            folder(&links[..1]),
            folder(&links[1..]),
            folder(&links),
            file("b.md", &links[1..]),
            file("c.md", &[]),
            file("d.md", &[]),
        ],
    );

    let kind = EdgeKind::Reference(LinkKind::Link);
    assert!(has_edge(&graph, "a", "b.md", kind));
    assert!(has_edge(&graph, "a", "c.md", kind));
    assert!(!has_edge(&graph, "a", "d.md", kind));
    assert!(has_edge(&graph, "b.md", "d.md", kind));
    assert_eq!(
        graph.omitted,
        Omitted {
            references_over_entry_limit: 4,
            ..Omitted::default()
        }
    );
}
