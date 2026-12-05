// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/record.first-run-status.v1.schema.json. Não edite à mão.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_abspath_v2::CommonAbspathV2;
use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use crate::support;
use crate::support::{ContractError, Pattern};

/// Status das ferramentas no primeiro uso. Resultado da consulta de status das ferramentas adaptadas no primeiro uso. Reaproveita os metadados não secretos permitidos por C1 quando o status é observado, registra a ausência de ferramenta sem saída nem caminho e registra falha de consulta só por código de erro estável e código de saída, nunca com saída bruta, credencial ou identificador de conta.
///
/// `urn:ads:record:first-run-status:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordFirstRunStatusV1 {
    pub version: RecordFirstRunStatusV1Version,
    pub checked_at: CommonTimestampV1,
    pub tools: RecordFirstRunStatusV1Tools,
}

/// `version` in `urn:ads:record:first-run-status:1`.
///
/// Always `1`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RecordFirstRunStatusV1Version;

impl RecordFirstRunStatusV1Version {
    pub const VALUE: i64 = 1;
}

impl Serialize for RecordFirstRunStatusV1Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for RecordFirstRunStatusV1Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_i64(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `tools` in `urn:ads:record:first-run-status:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<RecordFirstRunStatusV1ToolStatus>")]
pub struct RecordFirstRunStatusV1Tools(Vec<RecordFirstRunStatusV1ToolStatus>);

impl RecordFirstRunStatusV1Tools {
    pub const MAX_ITEMS: usize = 64;

    pub fn new(items: Vec<RecordFirstRunStatusV1ToolStatus>) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "RecordFirstRunStatusV1Tools",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[RecordFirstRunStatusV1ToolStatus] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<RecordFirstRunStatusV1ToolStatus> {
        self.0
    }
}

impl TryFrom<Vec<RecordFirstRunStatusV1ToolStatus>> for RecordFirstRunStatusV1Tools {
    type Error = ContractError;

    fn try_from(items: Vec<RecordFirstRunStatusV1ToolStatus>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<RecordFirstRunStatusV1Tools> for Vec<RecordFirstRunStatusV1ToolStatus> {
    fn from(value: RecordFirstRunStatusV1Tools) -> Vec<RecordFirstRunStatusV1ToolStatus> {
        value.0
    }
}

impl Serialize for RecordFirstRunStatusV1Tools {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Estado observado, ausência da ferramenta ou falha da consulta de status.
///
/// `$defs.tool_status` in `urn:ads:record:first-run-status:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "state")]
pub enum RecordFirstRunStatusV1ToolStatus {
    #[serde(rename = "observed")]
    Observed(RecordFirstRunStatusV1ToolStatusObserved),
    #[serde(rename = "unavailable")]
    Unavailable(RecordFirstRunStatusV1ToolStatusUnavailable),
    #[serde(rename = "failed")]
    Failed(RecordFirstRunStatusV1ToolStatusFailed),
}

/// `$defs.tool_status|observed` in `urn:ads:record:first-run-status:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordFirstRunStatusV1ToolStatusObserved {
    pub harness: CommonIdV1,
    pub exit_code: RecordFirstRunStatusV1ExitCode,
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub config_directory: Option<CommonAbspathV2>,
}

/// Código de saída de 32 bits com ou sem sinal informado pelo sistema operacional.
///
/// `$defs.exit_code` in `urn:ads:record:first-run-status:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "i64")]
pub struct RecordFirstRunStatusV1ExitCode(i64);

impl RecordFirstRunStatusV1ExitCode {
    pub fn new(value: i64) -> Result<Self, ContractError> {
        if (-2147483648..=4294967295).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordFirstRunStatusV1ExitCode",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for RecordFirstRunStatusV1ExitCode {
    type Error = ContractError;

    fn try_from(value: i64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordFirstRunStatusV1ExitCode> for i64 {
    fn from(value: RecordFirstRunStatusV1ExitCode) -> i64 {
        value.0
    }
}

impl Serialize for RecordFirstRunStatusV1ExitCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `$defs.tool_status|unavailable` in `urn:ads:record:first-run-status:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordFirstRunStatusV1ToolStatusUnavailable {
    pub harness: CommonIdV1,
}

/// `$defs.tool_status|failed` in `urn:ads:record:first-run-status:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordFirstRunStatusV1ToolStatusFailed {
    pub harness: CommonIdV1,
    pub error_code: RecordFirstRunStatusV1ErrorCode,
    #[serde(deserialize_with = "support::nullable")]
    pub exit_code: Option<RecordFirstRunStatusV1ExitCode>,
}

static RECORD_FIRST_RUN_STATUS_V1_ERROR_CODE_PATTERN: Pattern =
    Pattern::new(r"^E_[A-Z0-9_]{1,60}$");

/// Código estável da falha da consulta de status, sem texto livre nem saída do processo.
///
/// `$defs.error_code` in `urn:ads:record:first-run-status:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct RecordFirstRunStatusV1ErrorCode(String);

impl RecordFirstRunStatusV1ErrorCode {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("RecordFirstRunStatusV1ErrorCode", text))
        }
    }

    fn accepts(text: &str) -> bool {
        RECORD_FIRST_RUN_STATUS_V1_ERROR_CODE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RecordFirstRunStatusV1ErrorCode {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<RecordFirstRunStatusV1ErrorCode> for String {
    fn from(value: RecordFirstRunStatusV1ErrorCode) -> String {
        value.0
    }
}

impl fmt::Display for RecordFirstRunStatusV1ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RecordFirstRunStatusV1ErrorCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
