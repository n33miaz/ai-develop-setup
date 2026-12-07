// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/contract.local-api.server-message.v11.schema.json. Não edite à mão.

use serde::{Deserialize, Serialize};

use super::command_approval_list_response_v4::CommandApprovalListResponseV4;
use super::command_harness_list_response_v2::CommandHarnessListResponseV2;
use super::command_organize_apply_response_v1::CommandOrganizeApplyResponseV1;
use super::command_organize_plan_response_v1::CommandOrganizePlanResponseV1;
use super::command_queue_configured_response_v1::CommandQueueConfiguredResponseV1;
use super::command_queue_get_response_v2::CommandQueueGetResponseV2;
use super::command_response_v2::CommandResponseV2;
use super::event_envelope_v1::EventEnvelopeV1;

/// Mensagem do núcleo à interface. Mensagens do núcleo à interface pelo WebSocket da API local. A versão 11 acrescenta à :10 as respostas de organize.plan e de organize.apply.
///
/// `urn:ads:contract:local-api.server-message:11`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ContractLocalApiServerMessageV11 {
    Response(CommandResponseV2),
    HarnessListResponse(CommandHarnessListResponseV2),
    QueueGetResponse(CommandQueueGetResponseV2),
    QueueConfiguredResponse(CommandQueueConfiguredResponseV1),
    ApprovalListResponse(CommandApprovalListResponseV4),
    OrganizePlanResponse(CommandOrganizePlanResponseV1),
    OrganizeApplyResponse(CommandOrganizeApplyResponseV1),
    Envelope(EventEnvelopeV1),
}
