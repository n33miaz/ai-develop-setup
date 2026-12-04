//! Golden output per tool and for requests, missing markers, the size limit and precedence.

use ads_core::instructions::{Config, Error, Layer, Sources, Tool, render, render_request, winner};

const COMMON: &str = "# Regras\n\nTrabalhe em {{workspace}}.\n\
@other-provider Use outro provedor quando a cota acabar.\n\
@long Detalhe longo para {{owner}}.\n";
const PERSONAL: &str = "Autor: {{ owner }}.\n";

fn config() -> Config {
    let mut c = Config::new(2, 4096);
    c.values.insert("workspace".into(), "/work".into());
    c.values.insert("owner".into(), "dono".into());
    c.restricted_paths = vec!["/work/restricted".into()];
    c
}

fn sources() -> Sources<'static> {
    Sources {
        common: COMMON,
        personal: Some(PERSONAL),
    }
}

fn golden(name: &str) -> String {
    let path = format!(
        "{}/tests/golden/instructions/{name}.md",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

#[test]
fn each_tool_matches_its_golden_file() {
    for tool in Tool::ALL {
        let out = render(tool, &sources(), &config()).unwrap();
        assert_eq!(out, golden(tool.id()), "{}", tool.file_name());
    }
}

#[test]
fn request_variant_drops_long_lines_and_keeps_the_caveat() {
    let out = render_request(&sources(), &config()).unwrap();
    assert_eq!(out, golden("request"));
}

#[test]
fn other_provider_lines_carry_the_caveat_and_no_tag_leaks() {
    let out = render(Tool::Agents, &sources(), &config()).unwrap();
    assert!(out.contains("Use outro provedor quando a cota acabar. (fora de pasta restrita)"));
    assert!(!out.contains('@') && !out.contains("{{"));
}

#[test]
fn missing_marker_value_fails_with_a_typed_error() {
    let mut c = config();
    c.values.remove("owner");
    assert_eq!(
        render(Tool::Claude, &sources(), &c),
        Err(Error::MissingValue {
            layer: Layer::Common,
            name: "owner".into()
        })
    );
    let only_personal = Sources {
        common: "ok",
        personal: Some("{{nope}}"),
    };
    assert_eq!(
        render(Tool::Claude, &only_personal, &c),
        Err(Error::MissingValue {
            layer: Layer::Personal,
            name: "nope".into()
        })
    );
}

#[test]
fn a_long_line_unused_by_the_request_does_not_need_its_marker() {
    let mut c = config();
    c.values.remove("owner");
    let s = Sources {
        common: COMMON,
        personal: None,
    };
    assert!(render_request(&s, &c).is_ok());
}

#[test]
fn malformed_markers_fail_and_values_are_not_rescanned() {
    let c = config();
    for bad in ["a {{ b", "a {{}} b", "a {{x y}} b"] {
        let s = Sources {
            common: bad,
            personal: None,
        };
        assert_eq!(
            render(Tool::Qwen, &s, &c),
            Err(Error::MalformedMarker {
                layer: Layer::Common,
                line: 1
            }),
            "{bad}"
        );
    }
    let mut c = config();
    c.values.insert("workspace".into(), "{{owner}}".into());
    let out = render(Tool::Qwen, &sources(), &c).unwrap();
    assert!(out.contains("Trabalhe em {{owner}}."));
}

#[test]
fn size_limit_is_checked_on_the_whole_block() {
    let full = render(Tool::Gemini, &sources(), &config()).unwrap();
    let mut c = config();
    c.max_bytes = full.len();
    assert!(render(Tool::Gemini, &sources(), &c).is_ok());
    c.max_bytes = full.len() - 1;
    assert_eq!(
        render(Tool::Gemini, &sources(), &c),
        Err(Error::TooLarge {
            len: full.len(),
            max: full.len() - 1
        })
    );
}

#[test]
fn empty_restricted_path_is_refused() {
    let mut c = config();
    c.restricted_paths.push("  ".into());
    assert_eq!(
        render(Tool::Claude, &sources(), &c),
        Err(Error::EmptyRestrictedPath)
    );
}

#[test]
fn no_restricted_paths_means_no_section() {
    let mut c = config();
    c.restricted_paths.clear();
    assert!(
        !render(Tool::Claude, &sources(), &c)
            .unwrap()
            .contains("Pastas restritas")
    );
}

#[test]
fn precedence_runs_conversation_repository_restricted_personal_common() {
    assert_eq!(
        Layer::STRONGEST_FIRST.map(Layer::id),
        [
            "conversation",
            "repository",
            "restricted",
            "personal",
            "common"
        ]
    );
    let all = [
        (Layer::Common, "common"),
        (Layer::Personal, "personal"),
        (Layer::Restricted, "restricted"),
        (Layer::Repository, "repository"),
        (Layer::Conversation, "conversation"),
    ];
    for (i, expected) in Layer::STRONGEST_FIRST.iter().enumerate() {
        let rest: Vec<_> = all.iter().copied().filter(|(l, _)| l >= expected).collect();
        assert_eq!(winner(&rest), Some(expected.id()), "step {i}");
    }
    assert_eq!(winner::<u8>(&[]), None);
    let out = render(Tool::Claude, &sources(), &config()).unwrap();
    assert!(out.contains(
        "Precedência, da mais forte: conversation > repository > restricted > personal > common."
    ));
}
