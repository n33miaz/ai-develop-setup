// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.worker.refusal.v1.schema.json. Não edite à mão.

use serde::{Deserialize, Serialize};

/// Recusa remota do trabalhador. Código fechado e sem texto livre para a recusa remota de worker.claim:1 ou worker.result:1. Não contém identidade, fila, caminho nem conteúdo da tarefa.
///
/// `urn:ads:command:worker.refusal:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandWorkerRefusalV1 {
    #[serde(rename = "role_disabled")]
    RoleDisabled,
    #[serde(rename = "unknown_worker")]
    UnknownWorker,
    #[serde(rename = "revoked_worker")]
    RevokedWorker,
    #[serde(rename = "queue_unavailable")]
    QueueUnavailable,
    #[serde(rename = "conflict")]
    Conflict,
    #[serde(rename = "lease_id_in_use")]
    LeaseIdInUse,
    #[serde(rename = "not_holder")]
    NotHolder,
    #[serde(rename = "lease_expired")]
    LeaseExpired,
    #[serde(rename = "lease_ended")]
    LeaseEnded,
}

impl CommandWorkerRefusalV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RoleDisabled => "role_disabled",
            Self::UnknownWorker => "unknown_worker",
            Self::RevokedWorker => "revoked_worker",
            Self::QueueUnavailable => "queue_unavailable",
            Self::Conflict => "conflict",
            Self::LeaseIdInUse => "lease_id_in_use",
            Self::NotHolder => "not_holder",
            Self::LeaseExpired => "lease_expired",
            Self::LeaseEnded => "lease_ended",
        }
    }
}
