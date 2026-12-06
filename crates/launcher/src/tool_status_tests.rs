use std::{cell::RefCell, rc::Rc};

use super::*;
use crate::{
    first_run::{self, ToolState},
    installer_apply::run_install_with,
    plan::UserEnv,
    supervisor::tests::TestDir,
};

type Seen = Rc<RefCell<Vec<(String, Vec<String>, BTreeMap<String, String>)>>>;

struct Fake {
    result: Result<Output, Failure>,
    seen: Seen,
}

impl CommandRunner for Fake {
    fn run(&self, request: &Request) -> Result<Output, Failure> {
        self.seen.borrow_mut().push((
            request.program.to_owned(),
            request.args.iter().map(|arg| (*arg).to_owned()).collect(),
            request.env.clone(),
        ));
        self.result.clone()
    }
}

fn output(code: i32, stdout: &str) -> Result<Output, Failure> {
    Ok(Output {
        code: Some(code),
        stdout: stdout.as_bytes().to_vec(),
        truncated: false,
    })
}

fn source(tool: &str, result: Result<Output, Failure>) -> (ProbeSource, Seen) {
    let seen = Seen::default();
    let env = BTreeMap::from([("PATH".to_owned(), "x".to_owned())]);
    let probe = ProbeSource::new(
        tool,
        Box::new(Fake {
            result,
            seen: Rc::clone(&seen),
        }),
        env,
        Duration::from_secs(1),
        1024,
    );
    (probe, seen)
}

#[test]
fn a_logged_in_tool_reports_only_the_allowed_fields() {
    let json = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty",
        "subscriptionType":"max","configDirectory":"C:\\Users\\someone\\.claude-a"}"#;
    let (probe, seen) = source("claude", output(0, json));

    let status = probe.read().unwrap();

    assert!(status.logged_in);
    assert_eq!(status.harness.as_str(), "claude");
    assert_eq!(status.auth_method.unwrap().as_str(), "claude.ai");
    assert_eq!(status.plan_type.unwrap().as_str(), "max");
    // `firstParty` has upper-case letters, which the value filter refuses.
    assert!(status.provider.is_none());
    assert!(status.config_directory.is_some());
    assert_eq!(first_run::tool_state(&probe), ToolState::LoggedIn);
    let seen = seen.borrow();
    assert_eq!(seen[0].0, "claude");
    assert_eq!(seen[0].1, ["auth", "status"]);
}

#[test]
fn a_tool_that_is_not_logged_in_reports_not_logged_in() {
    let (probe, _) = source(
        "claude",
        output(1, r#"{"loggedIn":false,"authMethod":"none"}"#),
    );
    assert_eq!(first_run::tool_state(&probe), ToolState::NotLoggedIn);

    let (probe, _) = source("claude", output(1, "garbage"));
    assert_eq!(first_run::tool_state(&probe), ToolState::NotLoggedIn);

    let (probe, _) = source("codex", output(1, "Not logged in"));
    assert_eq!(first_run::tool_state(&probe), ToolState::NotLoggedIn);
}

#[test]
fn a_zero_exit_with_a_logged_out_body_is_not_logged_in() {
    let (probe, _) = source("claude", output(0, r#"{"loggedIn":false}"#));
    assert_eq!(first_run::tool_state(&probe), ToolState::NotLoggedIn);
}

#[test]
fn codex_text_gives_the_method_from_fixed_phrases_and_nothing_else() {
    let (probe, seen) = source(
        "codex",
        output(0, "Logged in using ChatGPT\nsk-secret-value\n"),
    );

    let status = probe.read().unwrap();

    assert!(status.logged_in);
    assert_eq!(status.auth_method.unwrap().as_str(), "chatgpt");
    assert!(status.provider.is_none() && status.plan_type.is_none());
    assert_eq!(seen.borrow()[0].1, ["login", "status"]);
}

#[test]
fn a_missing_binary_is_no_status_with_the_reason() {
    let (probe, _) = source("claude", Err(Failure::NotFound));
    assert_eq!(first_run::tool_state(&probe), ToolState::NoStatus);
    assert_eq!(probe.unavailable_reason(), Some("not_found"));
}

#[test]
fn a_timeout_is_no_status_with_the_reason() {
    let (probe, _) = source("codex", Err(Failure::Timeout));
    assert_eq!(first_run::tool_state(&probe), ToolState::NoStatus);
    assert_eq!(probe.unavailable_reason(), Some("timeout"));
}

#[test]
fn bad_exit_codes_and_unexpected_output_give_no_status() {
    let cases = [
        (output(2, "{}"), "exit_error"),
        (
            Ok(Output {
                code: None,
                stdout: Vec::new(),
                truncated: false,
            }),
            "exit_error",
        ),
        (output(0, "not json"), "unexpected_output"),
        (output(0, "[1,2]"), "unexpected_output"),
        (
            Ok(Output {
                code: Some(0),
                stdout: b"{\"loggedIn\":true}".to_vec(),
                truncated: true,
            }),
            "unexpected_output",
        ),
    ];
    for (result, reason) in cases {
        let (probe, _) = source("claude", result);
        assert!(probe.read().is_none());
        assert_eq!(probe.unavailable_reason(), Some(reason));
    }
}

#[test]
fn an_unknown_tool_is_unsupported_and_runs_nothing() {
    let (probe, seen) = source("other", output(0, "{}"));
    assert!(probe.read().is_none());
    assert_eq!(probe.unavailable_reason(), Some("unsupported"));
    assert!(seen.borrow().is_empty());
}

#[test]
fn fields_outside_the_allowed_list_are_dropped() {
    let json = r#"{"loggedIn":true,"authMethod":"oauth_token","email":"person@example.test",
        "accessToken":"sk-ant-secret-token","refreshToken":"rt-secret","organization":"Org",
        "provider":"sk-ant-secret-token-in-an-allowed-field-that-is-far-too-long"}"#;
    let (probe, _) = source("claude", output(0, json));

    let status = probe.read().unwrap();
    let text = serde_json::to_string(&status).unwrap();

    for secret in ["secret", "person@example", "Org", "rt-"] {
        assert!(!text.contains(secret), "{secret} leaked into {text}");
    }
    assert_eq!(status.auth_method.unwrap().as_str(), "oauth_token");
    assert!(status.provider.is_none());
}

#[test]
fn an_invalid_config_directory_is_dropped() {
    let json = r#"{"loggedIn":true,"configDirectory":"relative/dir"}"#;
    let (probe, _) = source("claude", output(0, json));
    assert!(probe.read().unwrap().config_directory.is_none());
}

#[test]
fn the_child_environment_keeps_only_allowed_names() {
    let env = child_environment(|name| Some(format!("value-of-{name}"))).unwrap();

    assert!(env.contains_key("PATH") || env.contains_key("Path"));
    for name in env.keys() {
        let upper = name.to_uppercase();
        assert!(
            !["TOKEN", "KEY", "SECRET", "CLAUDE_", "CODEX_", "ANTHROPIC_"]
                .iter()
                .any(|bad| upper.contains(bad)),
            "{name}"
        );
    }
    let hostile = child_environment(|name| match name {
        "PATH" => Some("p".into()),
        _ => None,
    })
    .unwrap();
    assert_eq!(hostile.get("PATH").map(String::as_str), Some("p"));
}

#[test]
fn the_system_runner_reports_a_missing_program() {
    let env = BTreeMap::new();
    let result = SystemRunner.run(&Request {
        program: "ads-no-such-tool-for-status-probe",
        args: &[],
        env: &env,
        timeout: Duration::from_secs(1),
        max_output: 64,
    });
    assert_eq!(result, Err(Failure::NotFound));
}

#[test]
fn the_apply_command_journals_the_probe_result_and_no_raw_output() {
    let dir = TestDir::new();
    let env = UserEnv {
        local_app_data: Some(dir.0.clone().into_os_string()),
        ..Default::default()
    };
    let secret = r#"{"loggedIn":true,"accessToken":"sk-ant-leak","authMethod":"api_key"}"#;

    let lines = run_install_with(
        true,
        false,
        env,
        None,
        &[],
        |_| {
            let (claude, _) = source("claude", output(0, secret));
            let (codex, _) = source("codex", Err(Failure::NotFound));
            Ok(vec![
                Box::new(claude) as Box<dyn StatusSource>,
                Box::new(codex),
            ])
        },
        Some(crate::installer_apply::tests::ready_probe()),
    )
    .unwrap();

    assert!(
        lines.contains(&"tool_status:claude: done".to_owned()),
        "{lines:?}"
    );
    let journal =
        std::fs::read_to_string(dir.0.join("ai-develop-setup").join("installer-apply.jsonl"))
            .unwrap();
    assert!(journal.contains("\"detail\":\"logged_in\""), "{journal}");
    assert!(
        journal.contains("\"detail\":\"no_status:not_found\""),
        "{journal}"
    );
    assert!(!journal.contains("sk-ant"), "{journal}");
}

#[test]
fn the_default_sources_cover_each_configured_tool_without_running_anything() {
    let config = crate::installer_config::InstallerConfig::defaults().unwrap();

    let sources = crate::installer_apply::status_sources(&config).unwrap();

    let names: Vec<_> = sources.iter().map(|source| source.harness()).collect();
    assert_eq!(names, ["claude", "codex"]);
}
