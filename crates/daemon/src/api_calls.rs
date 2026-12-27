//! Direct provider API calls: the adapter configuration, the spend guard and a transport, put
//! together once at startup. Off by default; no local API command reaches it yet.

use std::sync::{Arc, Mutex};

use crate::api::{UsageBudget, UsageProfile, UsageSnapshot, UsageSource, UsageTool};
use ads_adapter_api::{ApiConfig, CallOutcome, ChatRequest, HttpTransport, Transport, run_call};
use ads_core::spend::{Month, SpendGuard, SpendLimit};
use ads_core::vault::Vault;
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

pub struct ApiCalls<T> {
    config: ApiConfig,
    limit: SpendLimit,
    guard: Mutex<SpendGuard>,
    transport: T,
    /// Dates each usage reading; the tests replace it.
    clock: fn() -> OffsetDateTime,
}

/// Why a call did not start. Carries no provider alias, request text or key reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiCallError {
    UnknownProvider,
    /// The clock gives a date the usage record cannot hold.
    Clock,
}

impl<V: Vault> ApiCalls<HttpTransport<V>> {
    /// `None` while the adapter is off: no transport is built and the vault is not read.
    pub fn over_network(
        config: ApiConfig,
        vault: V,
        now: OffsetDateTime,
    ) -> Result<Option<Self>, ApiCallError> {
        if !config.enabled() {
            return Ok(None);
        }
        let transport = HttpTransport::new(vault, config.timeouts());
        Self::new(config, transport, now).map(Some)
    }
}

impl<T: Transport> ApiCalls<T> {
    /// The month starts with nothing spent: there is no usage ledger yet to rebuild it from.
    pub fn new(config: ApiConfig, transport: T, now: OffsetDateTime) -> Result<Self, ApiCallError> {
        let guard = SpendGuard::new(&config, utc_month(now)?.0, 0);
        let limit = SpendLimit::from(&config);
        Ok(Self {
            config,
            limit,
            guard: Mutex::new(guard),
            transport,
            clock: OffsetDateTime::now_utc,
        })
    }

    /// One call through [`run_call`]. Blocks while the transport sends, so an async caller runs
    /// it on a blocking thread. The caller writes `record` to the ledger.
    pub fn call(
        &self,
        provider: &str,
        request: &ChatRequest,
        now: OffsetDateTime,
    ) -> Result<CallOutcome, ApiCallError> {
        let provider = self
            .config
            .provider(provider)
            .ok_or(ApiCallError::UnknownProvider)?;
        let (month, timestamp) = utc_month(now)?;
        Ok(run_call(
            &self.transport,
            &self.guard,
            provider,
            request,
            month,
            &timestamp,
        ))
    }
}

/// The spend guard of the calls this daemon makes; it knows no account.
impl<T: Transport + Send + Sync + 'static> UsageSource for ApiCalls<T> {
    fn snapshot(&self) -> UsageSnapshot {
        let now = utc_month((self.clock)());
        let guard = self
            .guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The guard's month only advances when a call is authorized.
        let now = now.map_or(guard.month(), |(month, _)| month);
        let (month, spent_micro_usd) = guard.spent_in(now);
        UsageSnapshot {
            tools: Vec::new(),
            budget: Some(UsageBudget::new(
                month.year(),
                month.number(),
                self.limit,
                spent_micro_usd,
            )),
        }
    }
}

/// The configured accounts, plus the budget of the direct API calls when they are on.
struct StartupUsage<T> {
    tools: Vec<UsageTool>,
    calls: Option<Arc<ApiCalls<T>>>,
}

impl<T: Transport + Send + Sync + 'static> UsageSource for StartupUsage<T> {
    fn snapshot(&self) -> UsageSnapshot {
        UsageSnapshot {
            tools: self.tools.clone(),
            budget: self
                .calls
                .as_ref()
                .and_then(|calls| calls.snapshot().budget),
        }
    }
}

/// What the daemon binds to `usage.get` at startup. `tools` is the configuration the launcher
/// has already validated.
pub fn startup_usage<T: Transport + Send + Sync + 'static>(
    tools: &str,
    calls: Option<Arc<ApiCalls<T>>>,
) -> Arc<dyn UsageSource> {
    Arc::new(StartupUsage {
        tools: configured_accounts(tools),
        calls,
    })
}

/// One profile per alias under `[accounts.<tool>]`, never its folder. Nothing gives the daemon a
/// login status or a quota yet, so both take the form the contract has for "not observed".
fn configured_accounts(tools: &str) -> Vec<UsageTool> {
    let config: toml::Table = tools.parse().unwrap_or_default();
    let accounts = config.get("accounts").and_then(toml::Value::as_table);
    accounts
        .into_iter()
        .flatten()
        .filter_map(|(harness, aliases)| {
            let profiles: Vec<_> = aliases
                .as_table()?
                .keys()
                .map(|alias| UsageProfile {
                    account_alias: alias.clone(),
                    logged_in: false,
                    auth_method: None,
                    provider: None,
                    plan_type: None,
                    quota: None,
                })
                .collect();
            (!profiles.is_empty()).then(|| UsageTool {
                harness: harness.clone(),
                profiles,
            })
        })
        .collect()
}

/// The month and the whole-second RFC 3339 timestamp of the same UTC instant.
fn utc_month(now: OffsetDateTime) -> Result<(Month, String), ApiCallError> {
    let now = now
        .to_offset(UtcOffset::UTC)
        .replace_nanosecond(0)
        .map_err(|_| ApiCallError::Clock)?;
    let month = u16::try_from(now.year())
        .ok()
        .and_then(|year| Month::new(year, u8::from(now.month())))
        .ok_or(ApiCallError::Clock)?;
    let timestamp = now.format(&Rfc3339).map_err(|_| ApiCallError::Clock)?;
    Ok((month, timestamp))
}

#[cfg(test)]
#[path = "api_calls_tests.rs"]
mod tests;
