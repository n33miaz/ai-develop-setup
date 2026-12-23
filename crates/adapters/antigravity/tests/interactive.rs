use ads_adapter_antigravity::{
    AntigravityConfig, HARNESS_ID, LaunchError, Mode, Probe, open_params,
};
use ads_contracts::{
    CommandSessionOpenV1Params, ContractPtyHostRequestV1SessionOpenParams as OpenParams,
};
use ads_core::tool_launch::HostRules;

struct Present;

impl Probe for Present {
    fn is_file(&self, _: &str) -> bool {
        true
    }
    fn is_dir(&self, _: &str) -> bool {
        true
    }
}

fn open(harness: &str, args: &[&str]) -> Result<OpenParams, LaunchError> {
    let text = format!(
        "[workdirs]\nscratch = '/work'\n[tools.{HARNESS_ID}]\nprogram = '/opt/agy'\nargs = {args:?}\n"
    );
    let config = AntigravityConfig::from_toml_str(&text, HostRules::POSIX).unwrap();
    assert_eq!(config.mode(), Mode::Interactive);
    let request: CommandSessionOpenV1Params = serde_json::from_value(serde_json::json!({
        "session_id": "sess-01",
        "harness": harness,
        "workdir_alias": "scratch",
        "cols": 120,
        "rows": 30,
        "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE", "origin": "local"}
    }))
    .unwrap();
    open_params(&config, &request, Vec::<(String, String)>::new(), &Present)
}

#[test]
fn configured_arguments_cannot_turn_on_headless_mode() {
    for args in [
        &["-p", "text"][..],
        &["-p=text"],
        &["-ptext"],
        &["--print", "text"],
        &["--print=text"],
        &["-print", "text"],
        &["--prompt", "text"],
        &["--prompt=text"],
        &["-prompt=text"],
        &["--model", "some-model", "--print", "text"],
    ] {
        assert_eq!(
            open(HARNESS_ID, args),
            Err(LaunchError::Disabled),
            "{args:?}"
        );
    }
}

#[test]
fn interactive_arguments_are_kept_as_configured() {
    for args in [
        &[][..],
        &["--model", "some-model"],
        &["-i", "text"],
        &["--prompt-interactive", "text"],
        &["--prompt-interactive=text"],
        &["--project", "p"],
        &["print", "prompt"],
    ] {
        let params = open(HARNESS_ID, args).unwrap();
        let kept: Vec<&str> = params.args.iter().map(|arg| arg.as_str()).collect();
        assert_eq!(kept, args);
    }
}

#[test]
fn a_request_for_another_tool_is_reported_as_such() {
    assert_eq!(
        open("claude", &["--print"]),
        Err(LaunchError::UnknownHarness)
    );
}
