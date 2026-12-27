//! Context budget per session role: when to warn and when to ask for a handoff.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use serde::Deserialize;

use crate::handoff::HandoffPolicy;

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/handoff-budget.toml");

const MAX_TOKENS: u64 = 10_000_000;
const REPEAT_RANGE: std::ops::RangeInclusive<u64> = 1_000..=1_000_000;
const MAX_ROLE_CHARS: usize = 64;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    repeat_every_tokens: u64,
    roles: BTreeMap<String, RoleBudget>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RoleBudget {
    warn_tokens: u64,
    switch_tokens: Option<u64>,
    switch_transcript_bytes: Option<u64>,
}

#[derive(Debug)]
pub struct HandoffBudget {
    repeat_every_tokens: u64,
    roles: BTreeMap<String, RoleBudget>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PolicyError {
    Parse(String),
    NoRoles,
    RoleName(String),
    Repeat(u64),
    Warn { role: String, value: u64 },
    Switch { role: String, value: u64 },
    TranscriptBytes { role: String },
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(message) => write!(f, "invalid handoff budget: {message}"),
            Self::NoRoles => f.write_str("handoff budget defines no role"),
            Self::RoleName(name) => write!(f, "invalid role name {name:?}"),
            Self::Repeat(value) => write!(f, "repeat_every_tokens {value} is out of range"),
            Self::Warn { role, value } => {
                write!(f, "role {role}: warn_tokens {value} is out of range")
            }
            Self::Switch { role, value } => write!(
                f,
                "role {role}: switch_tokens {value} must exceed warn_tokens and stay in range"
            ),
            Self::TranscriptBytes { role } => {
                write!(f, "role {role}: switch_transcript_bytes must be positive")
            }
        }
    }
}

impl Error for PolicyError {}

/// Measurements of the session as last observed; `None` when not measured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Observation {
    pub context_tokens: Option<u64>,
    pub transcript_bytes: Option<u64>,
}

/// What the session was last told. The caller stores it between observations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Notified {
    #[default]
    Nothing,
    Warning,
    /// Asked to switch; the smallest context measured since that request, itself included.
    Switch {
        at_tokens: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Silent,
    Warn,
    Switch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub action: Action,
    /// State to store for the next observation, also when the action is `Silent`. The stage never
    /// moves back; only the size in `Notified::Switch` drops when the context shrinks.
    pub notified: Notified,
    /// Tokens left before the switch point, when the role has one and the context was measured.
    pub tokens_to_switch: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PlanError {
    UnknownRole(String),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRole(role) => write!(f, "no handoff budget for role {role:?}"),
        }
    }
}

impl Error for PlanError {}

impl HandoffBudget {
    pub fn from_toml(input: &str) -> Result<Self, PolicyError> {
        let raw: RawPolicy = toml::from_str(input)
            .map_err(|error| PolicyError::Parse(error.message().to_owned()))?;
        if !REPEAT_RANGE.contains(&raw.repeat_every_tokens) {
            return Err(PolicyError::Repeat(raw.repeat_every_tokens));
        }
        if raw.roles.is_empty() {
            return Err(PolicyError::NoRoles);
        }
        for (name, budget) in &raw.roles {
            validate_role(name, budget)?;
        }
        Ok(Self {
            repeat_every_tokens: raw.repeat_every_tokens,
            roles: raw.roles,
        })
    }

    pub fn role(&self, role: &str) -> Option<&RoleBudget> {
        self.roles.get(role)
    }

    /// Warns once past `warn_tokens`, then asks for a switch past either switch point and
    /// repeats that request each `repeat_every_tokens` of growth over the smallest context measured
    /// since the last one. With handoffs off, stays silent and leaves the state as it is.
    pub fn plan(
        &self,
        handoff: &HandoffPolicy,
        role: &str,
        observation: Observation,
        notified: Notified,
    ) -> Result<Plan, PlanError> {
        let budget = self
            .roles
            .get(role)
            .ok_or_else(|| PlanError::UnknownRole(role.to_owned()))?;
        let tokens = observation.context_tokens;
        let tokens_to_switch = budget
            .switch_tokens
            .zip(tokens)
            .map(|(limit, used)| limit.saturating_sub(used));
        let mut silent = Plan {
            action: Action::Silent,
            notified,
            tokens_to_switch,
        };
        if !handoff.is_enabled() {
            return Ok(silent);
        }
        if let Notified::Switch {
            at_tokens: Some(base),
        } = &mut silent.notified
        {
            *base = tokens.map_or(*base, |used| used.min(*base));
        }

        if budget.switch_due(observation) {
            let action = match notified {
                Notified::Switch { at_tokens } => {
                    if !self.reminder_due(at_tokens, tokens) {
                        return Ok(silent);
                    }
                    Action::Switch
                }
                Notified::Nothing | Notified::Warning => Action::Switch,
            };
            return Ok(Plan {
                action,
                notified: Notified::Switch { at_tokens: tokens },
                tokens_to_switch,
            });
        }

        let warn_due = tokens.is_some_and(|used| used >= budget.warn_tokens);
        if warn_due && notified == Notified::Nothing {
            return Ok(Plan {
                action: Action::Warn,
                notified: Notified::Warning,
                tokens_to_switch,
            });
        }
        Ok(silent)
    }

    fn reminder_due(&self, at_tokens: Option<u64>, tokens: Option<u64>) -> bool {
        match (at_tokens, tokens) {
            (_, None) => false,
            // The first measured context after an unmeasured request becomes the new base.
            (None, Some(_)) => true,
            (Some(at), Some(used)) => used.saturating_sub(at) >= self.repeat_every_tokens,
        }
    }
}

impl RoleBudget {
    pub fn warn_tokens(&self) -> u64 {
        self.warn_tokens
    }

    pub fn switch_tokens(&self) -> Option<u64> {
        self.switch_tokens
    }

    pub fn switch_transcript_bytes(&self) -> Option<u64> {
        self.switch_transcript_bytes
    }

    fn switch_due(&self, observation: Observation) -> bool {
        let over = |limit: Option<u64>, value: Option<u64>| {
            limit
                .zip(value)
                .is_some_and(|(limit, value)| value >= limit)
        };
        over(self.switch_tokens, observation.context_tokens)
            || over(self.switch_transcript_bytes, observation.transcript_bytes)
    }
}

fn validate_role(name: &str, budget: &RoleBudget) -> Result<(), PolicyError> {
    let valid_name = !name.is_empty()
        && name.len() <= MAX_ROLE_CHARS
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-');
    if !valid_name {
        return Err(PolicyError::RoleName(name.to_owned()));
    }
    if !(1..=MAX_TOKENS).contains(&budget.warn_tokens) {
        return Err(PolicyError::Warn {
            role: name.to_owned(),
            value: budget.warn_tokens,
        });
    }
    if let Some(switch) = budget.switch_tokens
        && (switch <= budget.warn_tokens || switch > MAX_TOKENS)
    {
        return Err(PolicyError::Switch {
            role: name.to_owned(),
            value: switch,
        });
    }
    if budget.switch_transcript_bytes == Some(0) {
        return Err(PolicyError::TranscriptBytes {
            role: name.to_owned(),
        });
    }
    Ok(())
}
