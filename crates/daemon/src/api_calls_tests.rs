use std::sync::atomic::{AtomicUsize, Ordering};

use ads_adapter_api::{
    CallError, Message, PreparedRequest, Role, TransportError, TransportResponse,
};
use ads_core::vault::{Secret, SecretName, VaultError};

use super::*;

const PROVIDER: &str = r#"
[providers.provider-a]
base_url = "https://api.example.com/v1"
model = "model-x"
input_usd_per_mtok = 1.0
output_usd_per_mtok = 2.0
price_version = "prices-1"
"#;

#[derive(Default)]
struct Answering(AtomicUsize);

impl Transport for Answering {
    fn send(&self, _: &PreparedRequest) -> Result<TransportResponse, TransportError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(TransportResponse {
            status: 200,
            body: br#"{"choices":[{"message":{"role":"assistant","content":"hi"}}],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#.to_vec(),
        })
    }
}

/// Fails the test if the network transport is built and the vault read while the adapter is off.
struct UntouchedVault;

impl Vault for UntouchedVault {
    fn store(&self, _: SecretName, _: &Secret) -> Result<(), VaultError> {
        panic!("vault written")
    }

    fn read(&self, _: SecretName) -> Result<Option<Secret>, VaultError> {
        panic!("vault read")
    }

    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        panic!("vault written")
    }
}

/// 2030-01-`day` at `hour`:`minute`:15.5 with an offset of `offset` hours.
fn at(day: u8, hour: u8, minute: u8, offset: i8) -> OffsetDateTime {
    time::Date::from_calendar_date(2030, time::Month::January, day)
        .unwrap()
        .with_hms_milli(hour, minute, 15, 500)
        .unwrap()
        .assume_offset(UtcOffset::from_hms(offset, 0, 0).unwrap())
}

fn request() -> ChatRequest {
    ChatRequest {
        messages: vec![Message {
            role: Role::User,
            content: "hello".into(),
        }],
        max_tokens: Some(10),
        temperature: None,
    }
}

fn config(head: &str) -> ApiConfig {
    ApiConfig::from_toml(&format!("{head}\n{PROVIDER}")).unwrap()
}

#[test]
fn the_default_configuration_builds_no_network_transport() {
    let now = at(15, 12, 0, 0);
    assert!(
        ApiCalls::over_network(ApiConfig::defaults(), UntouchedVault, now)
            .unwrap()
            .is_none()
    );
    assert!(
        ApiCalls::over_network(config(""), UntouchedVault, now)
            .unwrap()
            .is_none()
    );
    let on = config("enabled = true\nmonthly_cap_usd = 1.0");
    assert!(
        ApiCalls::over_network(on, UntouchedVault, now)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_call_goes_through_the_guard_and_dates_the_record_in_utc() {
    let calls = ApiCalls::new(
        config("enabled = true\nmonthly_cap_usd = 1.0"),
        Answering::default(),
        at(31, 22, 0, 0),
    )
    .unwrap();
    // 23:30 at -03:00 is already February in UTC: the guard moves to that month.
    let outcome = calls
        .call("provider-a", &request(), at(31, 23, 30, -3))
        .unwrap();
    assert_eq!(outcome.result.unwrap().text, "hi");
    let record = outcome.record.unwrap();
    assert_eq!(record.ts.to_string(), "2030-02-01T02:30:15Z");
    assert_eq!(calls.transport.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        outcome.spent_micro_usd,
        record.cost_estimate_micro_usd.get()
    );
}

#[test]
fn an_unknown_provider_or_a_disabled_adapter_sends_nothing() {
    let now = at(15, 12, 0, 0);
    let calls = ApiCalls::new(config(""), Answering::default(), now).unwrap();
    assert_eq!(
        calls.call("provider-b", &request(), now).unwrap_err(),
        ApiCallError::UnknownProvider
    );
    let outcome = calls.call("provider-a", &request(), now).unwrap();
    assert!(matches!(outcome.result, Err(CallError::Refused(_))));
    assert!(outcome.record.is_none());
    assert_eq!(calls.transport.0.load(Ordering::SeqCst), 0);
}

#[test]
fn usage_reports_the_configured_budget_and_its_spend() {
    let now = at(15, 12, 0, 0);
    let mut calls = ApiCalls::new(
        config("enabled = true\nmonthly_cap_usd = 20.0"),
        Answering::default(),
        now,
    )
    .unwrap();
    calls.clock = || at(15, 12, 0, 0);
    let before = calls.snapshot().budget.unwrap();
    assert_eq!(before.month, "2030-01");
    assert!(before.enabled);
    assert_eq!(before.monthly_cap_micro_usd, Some(20_000_000));
    assert_eq!(before.spent_micro_usd, 0);
    let _ = calls.call("provider-a", &request(), now).unwrap();
    assert!(calls.snapshot().budget.unwrap().spent_micro_usd > 0);
}

#[test]
fn usage_in_a_new_month_starts_empty_before_any_call() {
    let january = at(15, 12, 0, 0);
    let mut calls = ApiCalls::new(
        config("enabled = true\nmonthly_cap_usd = 20.0"),
        Answering::default(),
        january,
    )
    .unwrap();
    let _ = calls.call("provider-a", &request(), january).unwrap();
    calls.clock = || at(15, 12, 0, 0);
    let spent = calls.snapshot().budget.unwrap().spent_micro_usd;
    assert!(spent > 0);

    // 23:30 at -03:00 is already February in UTC.
    calls.clock = || at(31, 23, 30, -3);
    let february = calls.snapshot().budget.unwrap();
    assert_eq!(february.month, "2030-02");
    assert_eq!(february.spent_micro_usd, 0);
    assert_eq!(february.monthly_cap_micro_usd, Some(20_000_000));

    // Reading changes nothing: a clock set back still finds January's spend.
    calls.clock = || at(15, 12, 0, 0);
    let back = calls.snapshot().budget.unwrap();
    assert_eq!(back.month, "2030-01");
    assert_eq!(back.spent_micro_usd, spent);
}
