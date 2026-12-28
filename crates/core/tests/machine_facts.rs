use ads_core::gate::AbsPath;
use ads_core::machine_facts::{
    DEFAULT_POLICY, MachineFactsPolicy, PolicyError, SMALLEST_CAP, SessionKind, Sheet,
};
use serde::Deserialize;

const GOLDEN: &str = include_str!("golden/machine-facts.json");

#[derive(Deserialize)]
struct Case {
    name: String,
    kind: String,
    inject: bool,
    max_bytes: usize,
    sheet: Option<String>,
    prompt: String,
    expected: String,
}

fn policy(text: &str) -> MachineFactsPolicy {
    MachineFactsPolicy::from_toml(text).unwrap()
}

fn compose(policy: &MachineFactsPolicy, text: &str) -> String {
    let path = AbsPath::parse("/data/sheet.md").unwrap();
    policy.compose(
        "Do the task.\n",
        SessionKind::Executor,
        Some(Sheet { path: &path, text }),
    )
}

#[test]
fn composition_matches_the_cases_shared_with_the_tool() {
    let cases: Vec<Case> = serde_json::from_str(GOLDEN).unwrap();
    assert!(!cases.is_empty());
    for path in [r"C:\data\sheet.md", "/data/sheet.md"] {
        let sheet_path = AbsPath::parse(path).unwrap();
        for case in &cases {
            let kind = match case.kind.as_str() {
                "executor" => SessionKind::Executor,
                "coordination" => SessionKind::Coordination,
                other => panic!("unknown kind {other}"),
            };
            let policy = policy(&format!(
                "[sheet]\nmax_bytes = {}\n[prompt]\ninject = {}\n",
                case.max_bytes, case.inject
            ));
            let sheet = case.sheet.as_deref().map(|text| Sheet {
                path: &sheet_path,
                text,
            });
            assert_eq!(
                policy.compose(&case.prompt, kind, sheet),
                case.expected.replace("{sheet}", path),
                "{}",
                case.name
            );
        }
    }
}

#[test]
fn the_sheet_is_added_by_default_and_absent_keys_keep_their_default() {
    let shipped = policy(DEFAULT_POLICY);
    assert!(compose(&shipped, "- one\n").contains("- one"));
    for text in ["", "[prompt]\n", "[sheet]\ntimeout_seconds = 5\n"] {
        assert_eq!(policy(text), shipped, "{text:?}");
    }
    let off = policy("[prompt]\ninject = false\n");
    assert_eq!(compose(&off, "- one\n"), "Do the task.\n");
}

#[test]
fn a_setting_that_cannot_be_used_is_refused() {
    for text in [
        "[prompt]\ninject = \"false\"\n",
        "[sheet]\nmax_bytes = -1\n",
        "[sheet]\nmax_bytes = true\n",
        "prompt = false\n",
        "[prompt\n",
    ] {
        assert!(
            matches!(
                MachineFactsPolicy::from_toml(text),
                Err(PolicyError::Parse(_))
            ),
            "{text:?}"
        );
    }
    let cap = |value: usize| format!("[sheet]\nmax_bytes = {value}\n");
    assert_eq!(
        MachineFactsPolicy::from_toml(&cap(SMALLEST_CAP - 1)),
        Err(PolicyError::MaxBytes(SMALLEST_CAP - 1))
    );
    assert!(MachineFactsPolicy::from_toml(&cap(SMALLEST_CAP)).is_ok());
}
