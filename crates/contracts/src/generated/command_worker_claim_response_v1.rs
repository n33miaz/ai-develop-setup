// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.worker.claim.response.v1.schema.json. Não edite à mão.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_id_v1::CommonIdV1;
use super::common_queue_task_title_v1::CommonQueueTaskTitleV1;
use super::common_ulid_v1::CommonUlidV1;
use super::common_workdir_alias_v1::CommonWorkdirAliasV1;
use crate::support;
use crate::support::{ContractError, Pattern};

/// Resposta de worker.claim. Resposta aceita de worker.claim. lease é nulo quando não há tarefa que o trabalhador possa atender. A concessão leva só o necessário para uma tentativa: o texto da tarefa, o apelido, a ferramenta e o commit de partida, sem caminho nem credencial. lease_seconds conta do envio do primeiro pedido com aquela chave de idempotência, no relógio monotônico do trabalhador; a repetição (replayed) não renova o prazo.
///
/// `urn:ads:command:worker.claim.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerClaimResponseV1 {
    pub jsonrpc: CommandWorkerClaimResponseV1Jsonrpc,
    pub id: CommonUlidV1,
    pub result: CommandWorkerClaimResponseV1Result,
}

/// `jsonrpc` in `urn:ads:command:worker.claim.response:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandWorkerClaimResponseV1Jsonrpc;

impl CommandWorkerClaimResponseV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandWorkerClaimResponseV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandWorkerClaimResponseV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `result` in `urn:ads:command:worker.claim.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerClaimResponseV1Result {
    pub replayed: bool,
    #[serde(deserialize_with = "support::nullable")]
    pub lease: Option<CommandWorkerClaimResponseV1ResultLease>,
}

/// `result.lease` in `urn:ads:command:worker.claim.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerClaimResponseV1ResultLease {
    pub lease_id: CommonUlidV1,
    pub title: CommonQueueTaskTitleV1,
    pub workspace_alias: CommonWorkdirAliasV1,
    pub tool: CommonIdV1,
    pub base_commit: CommandWorkerClaimResponseV1ResultLeaseBaseCommit,
    pub lease_seconds: CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds,
}

static COMMAND_WORKER_CLAIM_RESPONSE_V1_RESULT_LEASE_BASE_COMMIT_PATTERN: Pattern =
    Pattern::new(r"^([0-9a-f]{40}|[0-9a-f]{64})$");

/// `result.lease.base_commit` in `urn:ads:command:worker.claim.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandWorkerClaimResponseV1ResultLeaseBaseCommit(String);

impl CommandWorkerClaimResponseV1ResultLeaseBaseCommit {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandWorkerClaimResponseV1ResultLeaseBaseCommit",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        COMMAND_WORKER_CLAIM_RESPONSE_V1_RESULT_LEASE_BASE_COMMIT_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandWorkerClaimResponseV1ResultLeaseBaseCommit {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandWorkerClaimResponseV1ResultLeaseBaseCommit> for String {
    fn from(value: CommandWorkerClaimResponseV1ResultLeaseBaseCommit) -> String {
        value.0
    }
}

impl fmt::Display for CommandWorkerClaimResponseV1ResultLeaseBaseCommit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandWorkerClaimResponseV1ResultLeaseBaseCommit {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `result.lease.lease_seconds` in `urn:ads:command:worker.claim.response:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u16")]
pub struct CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds(u16);

impl CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds {
    pub fn new(value: u16) -> Result<Self, ContractError> {
        if (60..=14400).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds {
    type Error = ContractError;

    fn try_from(value: u16) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds> for u16 {
    fn from(value: CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds) -> u16 {
        value.0
    }
}

impl Serialize for CommandWorkerClaimResponseV1ResultLeaseLeaseSeconds {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
