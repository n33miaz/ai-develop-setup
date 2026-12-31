//! The link and path targets of one Markdown text.

use ads_core::graph::{LinkKind, links::link_targets};

fn targets(source: &str, text: &str) -> Vec<(LinkKind, String)> {
    link_targets(source, text)
}

fn link(path: &str) -> (LinkKind, String) {
    (LinkKind::Link, path.to_owned())
}

fn cited(path: &str) -> (LinkKind, String) {
    (LinkKind::Path, path.to_owned())
}

#[test]
fn normalizes_links_and_cited_paths() {
    let text = "[a](../a.md#top) [b](<my notes/b.md?x=1>) `./src/c.rs` `src\\d.rs` \
                [e](sub\\e%20f.md \"title\")";
    assert_eq!(
        targets("docs/index.md", text),
        [
            cited("src/c.rs"),
            cited("src/d.rs"),
            link("a.md"),
            link("docs/my notes/b.md"),
            link("docs/sub/e f.md"),
        ]
    );
    assert_eq!(targets("docs\\index.md", "[a](a.md)"), [link("docs/a.md")]);
}

#[test]
fn leaves_out_names_mentions_web_links_and_code_blocks() {
    let text = "`notes.txt` owner/repo#1 [pr](https://github.com/o/r/pull/2) `o/r#3` \
                [web](https://example.org/a.md) [top](#top)\n\
                ```\n[x](x.md) `y/z.md`\n```\n";
    assert_eq!(targets("index.md", text), []);
}

#[test]
fn rejects_absolute_paths() {
    let text = "[a](/etc/a.md) [b](\\\\server\\share\\b.md) [c](C:/c.md) [d](\\d.md)\n\
                `/etc/e.md` `\\\\server\\share\\f.md` `C:\\g.md` `C:h/i.md` `~/j.md`\n";
    assert_eq!(targets("docs/index.md", text), []);
}

#[test]
fn rejects_traversal_outside_the_workspace() {
    let text = "[a](../../a.md) [b](..\\..\\b.md) [c](x/../../../c.md) `../d.md` `e/../../f.md` \
                [g](.../g.md) `h /i.md`";
    assert_eq!(targets("docs/index.md", text), []);
}

#[test]
fn takes_nothing_from_a_source_outside_the_workspace() {
    for source in ["", "/docs/a.md", "../a.md", "docs/../a.md", "C:/a.md"] {
        assert_eq!(targets(source, "[b](b.md) `c/d.md`"), [], "{source}");
    }
}
