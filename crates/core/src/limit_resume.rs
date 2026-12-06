//! Continue a headless session that the usage limit of its account cut.

use ads_contracts::CommonIdV1;
use serde::{Deserialize, Deserializer, de};

use crate::tool_launch::SwitchMode;

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/limit-resume.toml");

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum UnknownContext {
    Resume,
    Restart,
}

/// Which account wins when both the cut account and another one have room now.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Prefer {
    OtherAccount,
    SameAccount,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitResumePolicy {
    enabled: bool,
    #[serde(deserialize_with = "deserialize_output_chars")]
    max_output_chars: usize,
    #[serde(deserialize_with = "deserialize_attempts")]
    max_attempts: u32,
    #[serde(deserialize_with = "deserialize_tokens")]
    restart_above_tokens: u64,
    unknown_context: UnknownContext,
    prefer: Prefer,
    #[serde(deserialize_with = "deserialize_margin")]
    reset_margin_secs: u64,
    #[serde(deserialize_with = "deserialize_notices")]
    notices: Vec<Notice>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Notice {
    starts_with: String,
    contains: String,
}

/// Usage window of an account, as last observed. Never carries credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Open,
    /// Limited until this instant, in seconds since the epoch.
    ResetsAt(u64),
    /// Limited, with no known reset.
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Account {
    pub alias: CommonIdV1,
    pub window: Window,
}

/// The session that was cut and what is known about it.
#[derive(Clone, Debug)]
pub struct Cut<'a> {
    /// Account the session ran on; its window is [`Cut::resets_at_secs`], not an entry of the list.
    pub account: &'a CommonIdV1,
    pub resets_at_secs: Option<u64>,
    /// Continuations already launched for this run.
    pub attempts: u32,
    /// Context size of the last turn, in tokens, when measured.
    pub context_tokens: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Same session id, same account.
    Resume,
    /// Original prompt plus the progress file, in a new session.
    Restart,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub account: CommonIdV1,
    pub not_before_secs: u64,
    pub start: Start,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GiveUp {
    Disabled,
    AttemptsExhausted,
    /// No account has room and none has a known reset.
    NoKnownReset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Run(Attempt),
    /// Another account under the `propose` switch mode: runs only after confirmation.
    Propose(Attempt),
    GiveUp(GiveUp),
}

impl LimitResumePolicy {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    /// A short final output with a line that starts with a configured notice.
    pub fn is_cut_by_limit(&self, output: &str) -> bool {
        let output = output.trim();
        if output.is_empty() || output.chars().count() > self.max_output_chars {
            return false;
        }
        output.lines().any(|line| {
            let line = normalize(line.trim_start());
            self.notices.iter().any(|notice| {
                line.strip_prefix(&notice.starts_with)
                    .is_some_and(|rest| rest.contains(&notice.contains))
            })
        })
    }

    /// `accounts` lists the other configured accounts of the tool in preference order.
    pub fn plan(
        &self,
        cut: &Cut<'_>,
        switch: SwitchMode,
        accounts: &[Account],
        now_secs: u64,
    ) -> Plan {
        if !self.enabled {
            return Plan::GiveUp(GiveUp::Disabled);
        }
        if cut.attempts >= self.max_attempts {
            return Plan::GiveUp(GiveUp::AttemptsExhausted);
        }

        let same = self.ready_at(cut.resets_at_secs.map_or(Window::Unknown, Window::ResetsAt));
        let run_same = |at: u64| {
            Plan::Run(self.attempt(cut.account, at.max(now_secs), self.same_account_start(cut)))
        };
        if self.prefer == Prefer::SameAccount && same.is_some_and(|at| at <= now_secs) {
            return run_same(now_secs);
        }

        let others: Vec<(&Account, u64)> = match switch {
            SwitchMode::Manual => Vec::new(),
            SwitchMode::Propose | SwitchMode::Auto => accounts
                .iter()
                .filter(|account| account.alias != *cut.account)
                .filter_map(|account| Some((account, self.ready_at(account.window)?)))
                .collect(),
        };
        let other = |account: &Account, at: u64| {
            let attempt = self.attempt(&account.alias, at.max(now_secs), Start::Restart);
            if switch == SwitchMode::Auto {
                Plan::Run(attempt)
            } else {
                Plan::Propose(attempt)
            }
        };

        if let Some((account, at)) = others.iter().find(|(_, at)| *at <= now_secs) {
            return other(account, *at);
        }
        let earliest = others.iter().min_by_key(|(_, at)| *at);
        match (same, earliest) {
            (Some(at), Some((_, other_at))) if at <= *other_at => run_same(at),
            (Some(at), None) => run_same(at),
            (_, Some((account, at))) => other(account, *at),
            (None, None) => Plan::GiveUp(GiveUp::NoKnownReset),
        }
    }

    fn ready_at(&self, window: Window) -> Option<u64> {
        match window {
            Window::Open => Some(0),
            Window::ResetsAt(at) => Some(at.saturating_add(self.reset_margin_secs)),
            Window::Unknown => None,
        }
    }

    fn same_account_start(&self, cut: &Cut<'_>) -> Start {
        match cut.context_tokens {
            Some(tokens) if tokens > self.restart_above_tokens => Start::Restart,
            Some(_) => Start::Resume,
            None => match self.unknown_context {
                UnknownContext::Resume => Start::Resume,
                UnknownContext::Restart => Start::Restart,
            },
        }
    }

    fn attempt(&self, account: &CommonIdV1, not_before_secs: u64, start: Start) -> Attempt {
        Attempt {
            account: account.clone(),
            not_before_secs,
            start,
        }
    }
}

fn normalize(text: &str) -> String {
    text.replace('\u{2019}', "'").to_lowercase()
}

fn in_range<'de, D, T>(
    deserializer: D,
    range: std::ops::RangeInclusive<T>,
    name: &str,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + PartialOrd + std::fmt::Display,
{
    let value = T::deserialize(deserializer)?;
    if range.contains(&value) {
        Ok(value)
    } else {
        Err(de::Error::custom(format!(
            "{name} must be between {} and {}",
            range.start(),
            range.end()
        )))
    }
}

fn deserialize_output_chars<'de, D: Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
    in_range(deserializer, 1..=10_000, "max_output_chars")
}

fn deserialize_attempts<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, 1..=10, "max_attempts")
}

fn deserialize_tokens<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    in_range(deserializer, 1..=10_000_000, "restart_above_tokens")
}

fn deserialize_margin<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    in_range(deserializer, 0..=3600, "reset_margin_secs")
}

fn deserialize_notices<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Notice>, D::Error> {
    let notices = Vec::<Notice>::deserialize(deserializer)?;
    if notices.is_empty() {
        return Err(de::Error::custom("notices must list at least one notice"));
    }
    notices
        .into_iter()
        .map(|notice| {
            if notice.starts_with.trim().is_empty() || notice.contains.trim().is_empty() {
                Err(de::Error::custom(
                    "each notice needs starts_with and contains",
                ))
            } else {
                Ok(Notice {
                    starts_with: normalize(&notice.starts_with),
                    contains: normalize(&notice.contains),
                })
            }
        })
        .collect()
}
