// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.organize.plan.response.v1.schema.json. Não edite à mão.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_ulid_v1::CommonUlidV1;
use super::record_organize_plan_v1::RecordOrganizePlanV1;
use crate::support;

/// Resposta de organize.plan. Resposta JSON-RPC 2.0 aceita de organize.plan: o plano em ensaio (dry_run verdadeiro, nenhum item consentido). A recusa volta como command.response:2 com error.
///
/// `urn:ads:command:organize.plan.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOrganizePlanResponseV1 {
    pub jsonrpc: CommandOrganizePlanResponseV1Jsonrpc,
    pub id: CommonUlidV1,
    pub result: RecordOrganizePlanV1,
}

/// `jsonrpc` in `urn:ads:command:organize.plan.response:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandOrganizePlanResponseV1Jsonrpc;

impl CommandOrganizePlanResponseV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandOrganizePlanResponseV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandOrganizePlanResponseV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}
