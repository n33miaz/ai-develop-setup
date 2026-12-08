//! What `usage.get` serves: observed quota per account and the monthly spend guard, read-only.

use ads_core::spend::SpendLimit;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;

/// Window of the last quota observation, in percent of the window used.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct UsageQuota {
    pub five_hour_pct: Option<f64>,
    pub weekly_pct: Option<f64>,
}

/// One profile with the status fields tool status already allows; never the configuration
/// folder, a token or a key.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageProfile {
    pub account_alias: String,
    pub logged_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_type: Option<String>,
    pub quota: Option<UsageQuota>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageTool {
    pub harness: String,
    pub profiles: Vec<UsageProfile>,
}

/// The spend guard of the current month, in micro-dollars.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageBudget {
    pub month: String,
    pub enabled: bool,
    pub monthly_cap_micro_usd: Option<u64>,
    pub spent_micro_usd: u64,
}

impl UsageBudget {
    pub fn new(year: u16, month: u8, limit: SpendLimit, spent_micro_usd: u64) -> Self {
        Self {
            month: format!("{year:04}-{month:02}"),
            enabled: limit.enabled(),
            monthly_cap_micro_usd: limit.monthly_cap_micro_usd(),
            spent_micro_usd,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UsageSnapshot {
    pub tools: Vec<UsageTool>,
    pub budget: Option<UsageBudget>,
}

impl UsageSnapshot {
    /// The `result` of `usage.get`, or `None` when the snapshot breaks a rule the schema cannot
    /// state: a non-finite percentage (serde writes it as `null`, which reads as "never observed")
    /// or a repeated harness or account alias (the keys clients index by).
    pub(crate) fn result(&self) -> Option<Value> {
        let mut harnesses = HashSet::new();
        for tool in &self.tools {
            let mut aliases = HashSet::new();
            let unique = harnesses.insert(tool.harness.as_str())
                && tool
                    .profiles
                    .iter()
                    .all(|p| aliases.insert(p.account_alias.as_str()));
            let finite = tool.profiles.iter().filter_map(|p| p.quota).all(|q| {
                [q.five_hour_pct, q.weekly_pct]
                    .into_iter()
                    .flatten()
                    .all(f64::is_finite)
            });
            if !unique || !finite {
                return None;
            }
        }
        Some(json!({"tools": self.tools, "budget": self.budget}))
    }
}

/// Where `usage.get` reads from: the collectors and the spend guard of the daemon.
pub trait UsageSource: Send + Sync + 'static {
    fn snapshot(&self) -> UsageSnapshot;
}

/// No collector or guard bound: no tools and no budget.
pub struct DisabledUsage;
impl UsageSource for DisabledUsage {
    fn snapshot(&self) -> UsageSnapshot {
        UsageSnapshot::default()
    }
}
