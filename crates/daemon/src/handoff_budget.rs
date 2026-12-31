//! Stateful context budget observations for one session role.

use ads_adapter_collectors::context::context_usage;
use ads_core::handoff::HandoffPolicy;
use ads_core::handoff_budget::{HandoffBudget, Notified, Observation, Plan, PlanError};

/// Tracks which budget notice was last emitted for one session role.
#[derive(Debug)]
pub struct BudgetWatch {
    role: String,
    notified: Notified,
}

impl BudgetWatch {
    pub fn new(role: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            notified: Notified::Nothing,
        }
    }

    pub fn notified(&self) -> Notified {
        self.notified
    }

    pub fn observe(
        &mut self,
        budget: &HandoffBudget,
        handoff: &HandoffPolicy,
        observation: Observation,
    ) -> Result<Plan, PlanError> {
        let plan = budget.plan(handoff, &self.role, observation, self.notified)?;
        self.notified = plan.notified;
        Ok(plan)
    }

    /// Reads token counts from the supplied status JSON; no paths in the status are opened.
    pub fn observe_status(
        &mut self,
        budget: &HandoffBudget,
        handoff: &HandoffPolicy,
        status: &[u8],
        transcript_bytes: Option<u64>,
    ) -> Result<Plan, PlanError> {
        self.observe(
            budget,
            handoff,
            Observation {
                context_tokens: context_usage(status).map(|usage| usage.used),
                transcript_bytes,
            },
        )
    }
}
