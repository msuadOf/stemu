//! 计划判断转换为 tick 内命令，并从 typed 执行事实继续推进。

use super::*;
use crate::plans::quote_policy::{QuoteAction, QuoteDecision, QuoteReason};
use crate::plans::{AllocationGrant, PlanBook, PlanId, PlanStatus, PlanTarget};

mod actions;
mod commands;
#[cfg(test)]
mod continuation_tests;
mod interpreter;
mod routing;
mod types;

pub(in crate::session) use commands::{PlanCancelCause, PlanRouteCommand, PlanRouteOutcome};
pub(in crate::session) use interpreter::{PlanExecutionProgress, PlanExecutionRoute};
pub(in crate::session) use routing::WorkingPlanOrder;
use types::NewChildSpec;
pub use types::{
    PlanExecutionDisposition, PlanExecutionError, PlanExecutionReport, PlanExecutionRequest,
};

impl GameSession {
    pub(in crate::session) fn prepare_plan_observation(
        &self,
        plans: &PlanBook,
        request: PlanExecutionRequest,
    ) -> Result<PlanExecutionProgress, PlanExecutionError> {
        let plan = plans.plan(request.plan_id)?.clone();
        self.validate_plan_execution_request(&plan, &request)?;
        if matches!(
            request.decision.action,
            QuoteAction::Submit { .. } | QuoteAction::Replace { .. }
        ) && plan.status() != PlanStatus::Active
        {
            if plan.status() == PlanStatus::Completed {
                if plan.active_child_order_id().is_some() {
                    return Err(PlanExecutionError::IncompatibleExecutionState {
                        plan_id: plan.plan_id(),
                    });
                }
                return Ok(PlanExecutionProgress::Complete(PlanExecutionReport {
                    disposition: PlanExecutionDisposition::Waiting {
                        reason: QuoteReason::PendingReconsideration,
                    },
                }));
            }
            return Err(PlanExecutionError::PlanCannotSubmit {
                plan_id: plan.plan_id(),
                status: plan.status(),
            });
        }
        let remaining =
            plan.remaining_share_qty()
                .ok_or(PlanExecutionError::UnconvertedFractionTarget {
                    plan_id: plan.plan_id(),
                })?;
        match request.decision.action {
            QuoteAction::Wait => Ok(PlanExecutionProgress::Complete(PlanExecutionReport {
                disposition: PlanExecutionDisposition::Waiting {
                    reason: request.decision.reason,
                },
            })),
            QuoteAction::Keep { order_id } => {
                self.require_active_child(&plan, order_id)?;
                Ok(PlanExecutionProgress::Complete(PlanExecutionReport {
                    disposition: PlanExecutionDisposition::Kept {
                        order_id,
                        reason: request.decision.reason,
                    },
                }))
            }
            QuoteAction::Cancel { order_id } => {
                if !self.plan_child_is_cancellable_now() {
                    return Ok(PlanExecutionProgress::Complete(
                        self.pending_reconsideration(order_id, request.decision.reason),
                    ));
                }
                Ok(PlanExecutionProgress::cancel(
                    &plan,
                    order_id,
                    request.decision.reason,
                ))
            }
            QuoteAction::Replace {
                order_id,
                price,
                qty,
            } => {
                if !self.plan_child_is_cancellable_now() {
                    return Ok(PlanExecutionProgress::Complete(
                        self.pending_reconsideration(order_id, request.decision.reason),
                    ));
                }
                let child = NewChildSpec {
                    price,
                    qty,
                    remaining,
                    reason: request.decision.reason,
                };
                self.validate_new_child(&plan, &request.allocation, child)?;
                Ok(PlanExecutionProgress::replace(plan, child, order_id))
            }
            QuoteAction::Submit { price, qty } => {
                if let Some(progress) = self.active_plan_child_feedback(&plan)? {
                    return Ok(progress);
                }
                if plan.direction() == Side::Buy
                    && remaining < u64::from(self.state.setup.config.lot_size)
                {
                    return Ok(PlanExecutionProgress::Complete(PlanExecutionReport {
                        disposition: PlanExecutionDisposition::RemainingBelowBoardLot {
                            remaining_qty: remaining,
                        },
                    }));
                }
                let child = NewChildSpec {
                    price,
                    qty,
                    remaining,
                    reason: request.decision.reason,
                };
                self.validate_new_child(&plan, &request.allocation, child)?;
                self.submit_plan_child(&plan, child)
            }
        }
    }

    fn validate_plan_execution_request(
        &self,
        plan: &crate::plans::TradingPlan,
        request: &PlanExecutionRequest,
    ) -> Result<(), PlanExecutionError> {
        if !self.state.accounts.contains_key(&plan.account()) {
            return Err(PlanExecutionError::UnknownAccount {
                plan_id: plan.plan_id(),
                account: plan.account(),
            });
        }
        if !self.state.markets.contains_key(plan.code()) {
            return Err(PlanExecutionError::UnknownStock {
                plan_id: plan.plan_id(),
                code: *plan.code(),
            });
        }
        let session_day = self.stock_calendar_day(*plan.code())?.ok_or_else(|| {
            StepFatal::InvariantViolation {
                location: "plan_execution::validate_plan_execution_request".to_owned(),
                description: "closed 证券不可执行交易计划".to_owned(),
            }
        })?;
        if request.trading_day != session_day {
            return Err(PlanExecutionError::TradingDayMismatch {
                plan_id: plan.plan_id(),
                session_day,
                request_day: request.trading_day,
            });
        }
        if request.allocation.plan_id != plan.plan_id() || request.allocation.code != *plan.code() {
            return Err(PlanExecutionError::AllocationMismatch {
                plan_id: plan.plan_id(),
                allocation_plan_id: request.allocation.plan_id,
                allocation_code: request.allocation.code,
            });
        }
        Ok(())
    }
}
