use ads_adapter_antigravity::{
    AntigravityConfig, ConfigError, HARNESS_ID, LaunchError, Probe, open_params, open_with_role,
};
use ads_contracts::CommandSessionOpenV1Params;
use ads_core::tool_launch::HostRules;

const PROGRAM: &str = "/opt/agy";

struct Files;

impl Probe for Files {
    fn is_file(&self, path: &str) -> bool {
        path == PROGRAM
    }

    fn is_dir(&self, _: &str) -> bool {
        true
    }
}

fn build_config(keys: &str) -> Result<AntigravityConfig, ConfigError> {
    AntigravityConfig::from_toml_str(
        &format!(
            "[workdirs]\nscratch = '/work'\n[tools.antigravity]\nprogram = '{PROGRAM}'\n{keys}\n"
        ),
        HostRules::POSIX,
    )
}

fn request() -> CommandSessionOpenV1Params {
    serde_json::from_value(serde_json::json!({
        "_meta": {"idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE", "origin": "local"},
        "session_id": "s1", "harness": HARNESS_ID, "workdir_alias": "scratch",
        "cols": 80, "rows": 24,
    }))
    .unwrap()
}

fn open(
    config: &AntigravityConfig,
) -> Result<ads_contracts::ContractPtyHostRequestV1SessionOpenParams, LaunchError> {
    open_with_role(config, &request(), Vec::<(String, String)>::new(), &Files)
}

#[test]
fn unroled_launch_is_unchanged() {
    let config = build_config("args = ['--verbose']").unwrap();
    let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files).unwrap();
    let role_aware = open(&config).unwrap();
    assert_eq!(role_aware, plain);
}

#[test]
fn every_role_is_refused() {
    for role in ["worker", "coordinator", "one_off", "audit"] {
        let config = build_config(&format!("role = '{role}'\nargs = ['--verbose']")).unwrap();
        assert_eq!(open(&config), Err(LaunchError::RoleHookMissing), "{role}");
        let plain = open_params(&config, &request(), Vec::<(String, String)>::new(), &Files);
        assert_eq!(plain, Err(LaunchError::RoleHookMissing), "{role}");
    }
}

#[test]
fn publish_elevation_fails_closed() {
    let config = build_config("role = 'worker'\ncan_publish = true").unwrap();
    assert_eq!(open(&config), Err(LaunchError::RolePublishUnsupported));
}

#[test]
fn headless_refusal_is_preserved_for_role_launches() {
    let config = build_config("role = 'worker'\nargs = ['--print', 'text']").unwrap();
    assert_eq!(open(&config), Err(LaunchError::Disabled));
}

#[test]
fn open_params_cannot_skip_the_role() {
    let plain = |keys: &str| {
        let config = build_config(keys).unwrap();
        open_params(&config, &request(), Vec::<(String, String)>::new(), &Files)
    };
    assert_eq!(plain("role = 'audit'"), Err(LaunchError::RoleHookMissing));
    assert_eq!(
        plain("role = 'worker'\ncan_publish = true"),
        Err(LaunchError::RolePublishUnsupported)
    );
}
