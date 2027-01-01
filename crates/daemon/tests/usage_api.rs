//! `usage.get` through the authenticated local API: what is served, the refusals and the fields
//! that never leave the daemon.

#[path = "common/temp.rs"]
mod temp;

use ads_adapter_vault::OsVault;
use ads_core::spend::{MAX_SPENT_MICRO_USD, Month, SpendGuard, SpendLimit};
use ads_daemon::api::{ApiConfig, ApiError, DisabledLauncher, LocalApi};
use ads_daemon::api::{
    UsageBudget, UsageProfile, UsageQuota, UsageSnapshot, UsageSource, UsageTool,
};
use ads_daemon::api_calls::{ApiCalls, startup_usage};
use ads_daemon::events::new_id;
use ads_daemon::pty_client::{ClientConfig, PtyClient};
use ads_daemon::startup::load_config;
use ads_ptyhost::{FakeBackend, HostConfig, PtyHost, server};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<TcpStream>;

struct Fixture {
    port: u16,
    token: String,
    api: tokio::task::JoinHandle<Result<(), ApiError>>,
    peer: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.api.abort();
        self.peer.abort();
    }
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("test timeout")
}

async fn fixture(usage: Option<Arc<dyn UsageSource>>) -> Fixture {
    let backend = Arc::new(FakeBackend::with_echo());
    let host = Arc::new(PtyHost::new(backend, HostConfig::defaults()).unwrap());
    let (near, far) = tokio::io::duplex(262144);
    let peer = tokio::spawn(server::connection(host.clone(), far));
    let client = bounded(PtyClient::over(
        near,
        ClientConfig::recommended(host.config()),
    ))
    .await
    .unwrap();
    let mut api = LocalApi::bind(
        ApiConfig::from_toml_str("").unwrap(),
        client,
        Arc::new(DisabledLauncher),
    )
    .await
    .unwrap();
    if let Some(usage) = usage {
        api = api.with_usage(usage);
    }
    let port = api.port().unwrap();
    let url = api.launch_url().unwrap();
    let token = url.split_once("&token=").unwrap().1.to_owned();
    Fixture {
        port,
        token,
        api: tokio::spawn(api.run()),
        peer,
    }
}

async fn connect(f: &Fixture) -> Socket {
    let mut request = format!("ws://127.0.0.1:{}/", f.port)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", "http://127.0.0.1:5173".parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", f.port)).await.unwrap();
    bounded(tokio_tungstenite::client_async(request, stream))
        .await
        .unwrap()
        .0
}

fn command(method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({"idempotency_key": new_id().unwrap(), "origin": "local"});
    json!({"jsonrpc": "2.0", "id": new_id().unwrap(), "method": method, "params": params})
}

fn remote(mut value: Value) -> Value {
    value["params"]["_meta"]["origin"] = json!("remote");
    value["params"]["_meta"]["remote"] = json!({"device_id": "other", "signature": STANDARD.encode([0;64]), "nonce": STANDARD.encode([0;16]), "counter": 1, "expires_at": "2030-01-01T00:00:00Z"});
    value
}

fn valid(schema: &str, value: &Value) -> bool {
    ads_contracts::reencode(schema, value.clone())
        .unwrap()
        .is_ok()
}

async fn exchange(ws: &mut Socket, value: &Value) -> Value {
    bounded(ws.send(Message::Text(value.to_string().into())))
        .await
        .unwrap();
    let Message::Text(text) = bounded(ws.next()).await.unwrap().unwrap() else {
        panic!("expected text")
    };
    let reply: Value = serde_json::from_str(&text).unwrap();
    assert!(
        valid("urn:ads:contract:local-api.server-message:14", &reply),
        "{reply}"
    );
    if let Some(code) = reply["error"].get("code") {
        assert!(
            valid("urn:ads:contract:local-api.error-code:6", code),
            "{reply}"
        );
    }
    assert_eq!(reply["id"], value["id"]);
    reply
}

async fn authenticated(f: &Fixture) -> Socket {
    let mut ws = connect(f).await;
    let hello = exchange(&mut ws, &command("auth.hello", json!({"token": f.token}))).await;
    assert_eq!(hello["result"]["accepted"], true);
    ws
}

struct Fixed(UsageSnapshot);
impl UsageSource for Fixed {
    fn snapshot(&self) -> UsageSnapshot {
        self.0.clone()
    }
}

fn snapshot() -> UsageSnapshot {
    UsageSnapshot {
        tools: vec![UsageTool {
            harness: "tool-a".into(),
            profiles: vec![
                UsageProfile {
                    account_alias: "acct-01".into(),
                    logged_in: true,
                    auth_method: Some("oauth".into()),
                    provider: Some("provider-a".into()),
                    plan_type: Some("plan-a".into()),
                    quota: Some(UsageQuota {
                        five_hour_pct: Some(42.5),
                        weekly_pct: None,
                    }),
                },
                UsageProfile {
                    account_alias: "acct-02".into(),
                    logged_in: false,
                    auth_method: None,
                    provider: None,
                    plan_type: None,
                    quota: None,
                },
            ],
        }],
        budget: Some(UsageBudget::new(
            2026,
            12,
            SpendLimit::new(true, Some(50_000_000)).unwrap(),
            1_250_000,
        )),
    }
}

#[tokio::test]
async fn without_a_source_the_answer_has_no_tools_and_no_budget() {
    let f = fixture(None).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &command("usage.get", json!({}))).await;
    assert!(valid("urn:ads:command:usage.get.response:1", &reply));
    assert_eq!(reply["result"], json!({"tools": [], "budget": null}));
}

#[tokio::test]
async fn serves_the_quota_and_the_budget_of_the_source() {
    let f = fixture(Some(Arc::new(Fixed(snapshot())))).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &command("usage.get", json!({}))).await;
    assert!(valid("urn:ads:command:usage.get.response:1", &reply));
    let tool = &reply["result"]["tools"][0];
    assert_eq!(tool["harness"], "tool-a");
    assert_eq!(tool["profiles"][0]["quota"]["five_hour_pct"], 42.5);
    assert_eq!(tool["profiles"][0]["quota"]["weekly_pct"], Value::Null);
    assert_eq!(tool["profiles"][1]["quota"], Value::Null);
    assert_eq!(
        reply["result"]["budget"],
        json!({"month": "2026-12", "enabled": true, "monthly_cap_micro_usd": 50000000, "spent_micro_usd": 1250000})
    );
    let text = reply.to_string();
    for private in ["config_directory", "token", "secret", "\\\\", ":\\"] {
        assert!(!text.contains(private), "{private} in {text}");
    }
}

#[tokio::test]
async fn a_remote_origin_is_refused() {
    let f = fixture(Some(Arc::new(Fixed(snapshot())))).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &remote(command("usage.get", json!({})))).await;
    assert!(reply.get("result").is_none(), "{reply}");
    assert_eq!(reply["error"]["code"], ApiError::Remote.code());
}

#[tokio::test]
async fn a_snapshot_outside_the_contract_is_never_sent() {
    let mut bad = snapshot();
    bad.tools[0].profiles[0].quota = Some(UsageQuota {
        five_hour_pct: Some(150.0),
        weekly_pct: None,
    });
    let f = fixture(Some(Arc::new(Fixed(bad)))).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &command("usage.get", json!({}))).await;
    assert!(reply.get("result").is_none(), "{reply}");
    assert!(!reply.to_string().contains("150"), "{reply}");
    assert_eq!(reply["error"]["code"], ApiError::UsageInvalid.code());
    assert_eq!(reply["error"]["message"], ApiError::UsageInvalid.message());
    assert_ne!(
        ApiError::UsageInvalid.message(),
        ApiError::Storage.message()
    );
}

#[tokio::test]
async fn an_unknown_param_is_refused() {
    let f = fixture(None).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(
        &mut ws,
        &command("usage.get", json!({"account": "acct-01"})),
    )
    .await;
    assert_eq!(reply["error"]["code"], ApiError::Invalid.code());
}

async fn refused_as_invalid(snapshot: UsageSnapshot) {
    let f = fixture(Some(Arc::new(Fixed(snapshot)))).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &command("usage.get", json!({}))).await;
    assert!(reply.get("result").is_none(), "{reply}");
    assert_eq!(reply["error"]["code"], ApiError::UsageInvalid.code());
    assert_eq!(reply["error"]["message"], ApiError::UsageInvalid.message());
}

#[tokio::test]
async fn a_non_finite_percentage_is_never_sent_as_null() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut bad = snapshot();
        bad.tools[0].profiles[0].quota = Some(UsageQuota {
            five_hour_pct: Some(10.0),
            weekly_pct: Some(value),
        });
        refused_as_invalid(bad).await;
    }
}

#[tokio::test]
async fn a_repeated_harness_is_never_sent() {
    let mut bad = snapshot();
    let mut twin = bad.tools[0].clone();
    twin.profiles.truncate(1);
    bad.tools.push(twin);
    refused_as_invalid(bad).await;
}

#[tokio::test]
async fn a_repeated_account_alias_is_never_sent() {
    let mut bad = snapshot();
    bad.tools[0].profiles[1].account_alias = "acct-01".into();
    refused_as_invalid(bad).await;
}

#[tokio::test]
async fn a_total_above_the_cap_is_served() {
    let mut over = snapshot();
    let cap = ads_core::spend::MAX_MONTHLY_CAP_MICRO_USD;
    over.budget = Some(UsageBudget::new(
        2026,
        12,
        SpendLimit::new(true, Some(cap)).unwrap(),
        cap + 250_000,
    ));
    let f = fixture(Some(Arc::new(Fixed(over)))).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &command("usage.get", json!({}))).await;
    assert!(
        valid("urn:ads:command:usage.get.response:1", &reply),
        "{reply}"
    );
    assert_eq!(reply["result"]["budget"]["spent_micro_usd"], cap + 250_000);
}

/// The answer of `usage.get` for a user file, through the same steps as the daemon startup.
async fn served_at_startup(user_file: &str) -> Value {
    let scratch = temp::Scratch::with_files(
        &format!("daemon-usage-{}", new_id().unwrap()),
        &["config.toml"],
    );
    let path = scratch.path().join("config.toml");
    std::fs::write(&path, user_file).unwrap();
    let args = ["--config".to_owned(), path.to_str().unwrap().to_owned()];
    let (_, _, tools, _, api_adapter, _) = load_config(args.into_iter()).unwrap();
    let calls =
        ApiCalls::over_network(api_adapter, OsVault, time::OffsetDateTime::now_utc()).unwrap();
    let f = fixture(Some(startup_usage(&tools, calls.map(Arc::new)))).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &command("usage.get", json!({}))).await;
    assert!(
        valid("urn:ads:command:usage.get.response:1", &reply),
        "{reply}"
    );
    assert!(!reply.to_string().contains("sentinel"), "{reply}");
    reply["result"].clone()
}

const ACCOUNTS: &str = r#"
[accounts.claude.primary]
profile_dir = "/profiles/sentinel-a"
[accounts.claude.secondary]
profile_dir = "/profiles/sentinel-b"
[accounts.codex.primary]
profile_dir = "/profiles/sentinel-c"
"#;

#[tokio::test]
async fn startup_serves_each_configured_account_without_an_observation() {
    let unobserved =
        |alias: &str| json!({"account_alias": alias, "logged_in": false, "quota": null});
    let tools = json!([
        {"harness": "claude", "profiles": [unobserved("primary"), unobserved("secondary")]},
        {"harness": "codex", "profiles": [unobserved("primary")]},
    ]);
    // The accounts do not depend on the direct API calls, which are off by default.
    let off = served_at_startup(ACCOUNTS).await;
    assert_eq!(off, json!({"tools": tools, "budget": null}));

    let on = served_at_startup(&format!(
        "[api_adapter]\nenabled = true\nmonthly_cap_usd = 5.0\n{ACCOUNTS}"
    ))
    .await;
    assert_eq!(on["tools"], tools);
    assert_eq!(on["budget"]["monthly_cap_micro_usd"], 5_000_000);
    assert_eq!(on["budget"]["spent_micro_usd"], 0);
}

#[tokio::test]
async fn startup_without_accounts_lists_no_tool() {
    for user_file in ["", "[accounts.claude]\n"] {
        let result = served_at_startup(user_file).await;
        assert_eq!(result, json!({"tools": [], "budget": null}), "{user_file}");
    }
}

#[tokio::test]
async fn a_month_total_above_the_safe_integers_keeps_the_answer() {
    let limit = SpendLimit::new(true, Some(50_000_000)).unwrap();
    let month = Month::new(2026, 12).unwrap();
    for (first, second) in [(1, MAX_SPENT_MICRO_USD - 1), (1, MAX_SPENT_MICRO_USD)] {
        let mut guard = SpendGuard::new(limit, month, 0);
        let one = guard.authorize(month, 1).unwrap();
        let two = guard.authorize(month, 1).unwrap();
        guard.settle(one, first).unwrap();
        guard.settle(two, second).unwrap();
        let mut full = snapshot();
        full.budget = Some(UsageBudget::new(2026, 12, limit, guard.spent_micro_usd()));
        let f = fixture(Some(Arc::new(Fixed(full)))).await;
        let mut ws = authenticated(&f).await;
        let reply = exchange(&mut ws, &command("usage.get", json!({}))).await;
        let result = &reply["result"];
        assert_eq!(
            result["budget"]["spent_micro_usd"], MAX_SPENT_MICRO_USD,
            "{reply}"
        );
        assert_eq!(
            result["tools"][0]["profiles"][0]["quota"]["five_hour_pct"],
            42.5
        );
    }
}
