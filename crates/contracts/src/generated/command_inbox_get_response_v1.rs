// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.inbox.get.response.v1.schema.json. Não edite à mão.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_ulid_v1::CommonUlidV1;
use super::record_inbox_counts_v1::RecordInboxCountsV1;
use crate::support;

/// Resposta de inbox.get. Resposta JSON-RPC 2.0 aceita de inbox.get: o registro de contagens que o gravador da caixa deixou, ou null quando ele falta, não pode ser lido, foge do contrato ou é antigo demais. A recusa volta como command.response:2 com error.
///
/// `urn:ads:command:inbox.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandInboxGetResponseV1 {
    pub jsonrpc: CommandInboxGetResponseV1Jsonrpc,
    pub id: CommonUlidV1,
    pub result: CommandInboxGetResponseV1Result,
}

/// `jsonrpc` in `urn:ads:command:inbox.get.response:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandInboxGetResponseV1Jsonrpc;

impl CommandInboxGetResponseV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandInboxGetResponseV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandInboxGetResponseV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `result` in `urn:ads:command:inbox.get.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandInboxGetResponseV1Result {
    #[serde(deserialize_with = "support::nullable")]
    pub counts: Option<RecordInboxCountsV1>,
}
