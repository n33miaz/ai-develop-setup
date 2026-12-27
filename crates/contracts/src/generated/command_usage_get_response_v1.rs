// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.usage.get.response.v1.schema.json. Não edite à mão.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Number;

use super::common_id_v1::CommonIdV1;
use super::common_ulid_v1::CommonUlidV1;
use crate::support;
use crate::support::{ContractError, Pattern};

/// Resposta de usage.get. Resposta JSON-RPC 2.0 aceita de usage.get: por ferramenta, os perfis com os metadados de status permitidos (nunca a pasta de configuração nem credencial) e a última janela de cota observada, mais o estado do guarda de gasto mensal em micro-dólares. Sem fontes ligadas, tools é vazio e budget é null. A recusa volta como command.response:2 com error.
///
/// `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetResponseV1 {
    pub jsonrpc: CommandUsageGetResponseV1Jsonrpc,
    pub id: CommonUlidV1,
    pub result: CommandUsageGetResponseV1Result,
}

/// `jsonrpc` in `urn:ads:command:usage.get.response:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandUsageGetResponseV1Jsonrpc;

impl CommandUsageGetResponseV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandUsageGetResponseV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandUsageGetResponseV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `result` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetResponseV1Result {
    pub tools: CommandUsageGetResponseV1ResultTools,
    #[serde(deserialize_with = "support::nullable")]
    pub budget: Option<CommandUsageGetResponseV1ResultBudget>,
}

/// Uma entrada por harness, sem repetição; em cada uma, um perfil por account_alias. O JSON Schema não expressa unicidade por campo: o núcleo recusa a resposta com chave repetida.
///
/// `result.tools` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommandUsageGetResponseV1ResultToolsItem>")]
pub struct CommandUsageGetResponseV1ResultTools(Vec<CommandUsageGetResponseV1ResultToolsItem>);

impl CommandUsageGetResponseV1ResultTools {
    pub fn new(
        items: Vec<CommandUsageGetResponseV1ResultToolsItem>,
    ) -> Result<Self, ContractError> {
        if support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "CommandUsageGetResponseV1ResultTools",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommandUsageGetResponseV1ResultToolsItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommandUsageGetResponseV1ResultToolsItem> {
        self.0
    }
}

impl TryFrom<Vec<CommandUsageGetResponseV1ResultToolsItem>>
    for CommandUsageGetResponseV1ResultTools
{
    type Error = ContractError;

    fn try_from(
        items: Vec<CommandUsageGetResponseV1ResultToolsItem>,
    ) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<CommandUsageGetResponseV1ResultTools> for Vec<CommandUsageGetResponseV1ResultToolsItem> {
    fn from(
        value: CommandUsageGetResponseV1ResultTools,
    ) -> Vec<CommandUsageGetResponseV1ResultToolsItem> {
        value.0
    }
}

impl Serialize for CommandUsageGetResponseV1ResultTools {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `result.tools[]` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetResponseV1ResultToolsItem {
    pub harness: CommonIdV1,
    pub profiles: CommandUsageGetResponseV1ResultToolsItemProfiles,
}

/// `result.tools[].profiles` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommandUsageGetResponseV1ResultToolsItemProfilesItem>")]
pub struct CommandUsageGetResponseV1ResultToolsItemProfiles(
    Vec<CommandUsageGetResponseV1ResultToolsItemProfilesItem>,
);

impl CommandUsageGetResponseV1ResultToolsItemProfiles {
    pub fn new(
        items: Vec<CommandUsageGetResponseV1ResultToolsItemProfilesItem>,
    ) -> Result<Self, ContractError> {
        if support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "CommandUsageGetResponseV1ResultToolsItemProfiles",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommandUsageGetResponseV1ResultToolsItemProfilesItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommandUsageGetResponseV1ResultToolsItemProfilesItem> {
        self.0
    }
}

impl TryFrom<Vec<CommandUsageGetResponseV1ResultToolsItemProfilesItem>>
    for CommandUsageGetResponseV1ResultToolsItemProfiles
{
    type Error = ContractError;

    fn try_from(
        items: Vec<CommandUsageGetResponseV1ResultToolsItemProfilesItem>,
    ) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<CommandUsageGetResponseV1ResultToolsItemProfiles>
    for Vec<CommandUsageGetResponseV1ResultToolsItemProfilesItem>
{
    fn from(
        value: CommandUsageGetResponseV1ResultToolsItemProfiles,
    ) -> Vec<CommandUsageGetResponseV1ResultToolsItemProfilesItem> {
        value.0
    }
}

impl Serialize for CommandUsageGetResponseV1ResultToolsItemProfiles {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `result.tools[].profiles[]` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetResponseV1ResultToolsItemProfilesItem {
    pub account_alias: CommonIdV1,
    pub logged_in: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub auth_method: Option<CommonIdV1>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub provider: Option<CommonIdV1>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub plan_type: Option<CommonIdV1>,
    #[serde(deserialize_with = "support::nullable")]
    pub quota: Option<CommandUsageGetResponseV1ResultToolsItemProfilesItemQuota>,
}

/// `result.tools[].profiles[].quota` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetResponseV1ResultToolsItemProfilesItemQuota {
    #[serde(deserialize_with = "support::nullable")]
    pub five_hour_pct: Option<CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaFiveHourPct>,
    #[serde(deserialize_with = "support::nullable")]
    pub weekly_pct: Option<CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaWeeklyPct>,
}

/// `result.tools[].profiles[].quota.five_hour_pct` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Number")]
pub struct CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaFiveHourPct(Number);

impl CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaFiveHourPct {
    pub fn new(value: Number) -> Result<Self, ContractError> {
        if value
            .as_f64()
            .is_some_and(|number| (0.0..=100.0).contains(&number))
        {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaFiveHourPct",
                value.to_string(),
            ))
        }
    }

    pub fn get(&self) -> &Number {
        &self.0
    }
}

impl TryFrom<Number> for CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaFiveHourPct {
    type Error = ContractError;

    fn try_from(value: Number) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaFiveHourPct> for Number {
    fn from(value: CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaFiveHourPct) -> Number {
        value.0
    }
}

impl Serialize for CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaFiveHourPct {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `result.tools[].profiles[].quota.weekly_pct` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Number")]
pub struct CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaWeeklyPct(Number);

impl CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaWeeklyPct {
    pub fn new(value: Number) -> Result<Self, ContractError> {
        if value
            .as_f64()
            .is_some_and(|number| (0.0..=100.0).contains(&number))
        {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaWeeklyPct",
                value.to_string(),
            ))
        }
    }

    pub fn get(&self) -> &Number {
        &self.0
    }
}

impl TryFrom<Number> for CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaWeeklyPct {
    type Error = ContractError;

    fn try_from(value: Number) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaWeeklyPct> for Number {
    fn from(value: CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaWeeklyPct) -> Number {
        value.0
    }
}

impl Serialize for CommandUsageGetResponseV1ResultToolsItemProfilesItemQuotaWeeklyPct {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `result.budget` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetResponseV1ResultBudget {
    pub month: CommandUsageGetResponseV1ResultBudgetMonth,
    pub enabled: bool,
    #[serde(deserialize_with = "support::nullable")]
    pub monthly_cap_micro_usd: Option<CommandUsageGetResponseV1ResultBudgetMonthlyCapMicroUsd>,
    pub spent_micro_usd: CommandUsageGetResponseV1ResultBudgetSpentMicroUsd,
}

static COMMAND_USAGE_GET_RESPONSE_V1_RESULT_BUDGET_MONTH_PATTERN: Pattern =
    Pattern::new(r"^[0-9]{4}-(0[1-9]|1[0-2])$");

/// `result.budget.month` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandUsageGetResponseV1ResultBudgetMonth(String);

impl CommandUsageGetResponseV1ResultBudgetMonth {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandUsageGetResponseV1ResultBudgetMonth",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        COMMAND_USAGE_GET_RESPONSE_V1_RESULT_BUDGET_MONTH_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandUsageGetResponseV1ResultBudgetMonth {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandUsageGetResponseV1ResultBudgetMonth> for String {
    fn from(value: CommandUsageGetResponseV1ResultBudgetMonth) -> String {
        value.0
    }
}

impl fmt::Display for CommandUsageGetResponseV1ResultBudgetMonth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandUsageGetResponseV1ResultBudgetMonth {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `result.budget.monthly_cap_micro_usd` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u64")]
pub struct CommandUsageGetResponseV1ResultBudgetMonthlyCapMicroUsd(u64);

impl CommandUsageGetResponseV1ResultBudgetMonthlyCapMicroUsd {
    pub fn new(value: u64) -> Result<Self, ContractError> {
        if (0..=1000000000000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "CommandUsageGetResponseV1ResultBudgetMonthlyCapMicroUsd",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for CommandUsageGetResponseV1ResultBudgetMonthlyCapMicroUsd {
    type Error = ContractError;

    fn try_from(value: u64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<CommandUsageGetResponseV1ResultBudgetMonthlyCapMicroUsd> for u64 {
    fn from(value: CommandUsageGetResponseV1ResultBudgetMonthlyCapMicroUsd) -> u64 {
        value.0
    }
}

impl Serialize for CommandUsageGetResponseV1ResultBudgetMonthlyCapMicroUsd {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Total liquidado no mês; pode passar do teto, porque a liquidação soma o custo real sem limitá-lo ao teto. O valor máximo quer dizer esse total ou mais.
///
/// `result.budget.spent_micro_usd` in `urn:ads:command:usage.get.response:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u64")]
pub struct CommandUsageGetResponseV1ResultBudgetSpentMicroUsd(u64);

impl CommandUsageGetResponseV1ResultBudgetSpentMicroUsd {
    pub fn new(value: u64) -> Result<Self, ContractError> {
        if (0..=9007199254740991).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "CommandUsageGetResponseV1ResultBudgetSpentMicroUsd",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for CommandUsageGetResponseV1ResultBudgetSpentMicroUsd {
    type Error = ContractError;

    fn try_from(value: u64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<CommandUsageGetResponseV1ResultBudgetSpentMicroUsd> for u64 {
    fn from(value: CommandUsageGetResponseV1ResultBudgetSpentMicroUsd) -> u64 {
        value.0
    }
}

impl Serialize for CommandUsageGetResponseV1ResultBudgetSpentMicroUsd {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
