use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContinuousCancellationCause {
    #[cfg(test)]
    Voluntary,
    Expired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ContinuousCancellationFact {
    pub(super) account: AccountId,
    pub(super) code: StockId,
    pub(super) order_id: OrderId,
    pub(super) side: Side,
    pub(super) remaining_qty: u64,
}

#[derive(Debug)]
pub(super) enum ContinuousCancellationError {
    UnknownStock,
    OrderNotFound,
    OrderAlreadyFilled,
    NotOrderOwner,
    Market(MarketError),
    Plan(crate::plans::PlanError),
    #[cfg(feature = "simulation-diagnostics")]
    Causal(StepFatal),
}

impl GameSession {
    pub(super) fn cancel_continuous_order_state_only(
        &mut self,
        account: AccountId,
        code: StockId,
        order_id: OrderId,
        cause: ContinuousCancellationCause,
    ) -> Result<ContinuousCancellationFact, ContinuousCancellationError> {
        #[cfg(not(feature = "simulation-diagnostics"))]
        let _ = cause;
        let market = self
            .state
            .markets
            .get(&code)
            .ok_or(ContinuousCancellationError::UnknownStock)?;
        let mut candidate_market = market.clone();
        let order = match candidate_market.cancel(order_id) {
            Ok(order) => order,
            Err(MarketError::OrderBook(OrderError::OrderAlreadyFilled(_))) => {
                return Err(if market.filled_order_owner(order_id) == Some(account) {
                    ContinuousCancellationError::OrderAlreadyFilled
                } else {
                    ContinuousCancellationError::NotOrderOwner
                });
            }
            Err(MarketError::OrderBook(OrderError::OrderNotFound(_))) => {
                return Err(ContinuousCancellationError::OrderNotFound);
            }
            Err(error) => return Err(ContinuousCancellationError::Market(error)),
        };
        if order.owner != account {
            return Err(ContinuousCancellationError::NotOrderOwner);
        }

        self.record_parent_order_canceled(account, &code, order_id)
            .map_err(ContinuousCancellationError::Plan)?;
        #[cfg(feature = "simulation-diagnostics")]
        self.causal_terminated((account, order_id, order.qty), &code, cause.termination())
            .map_err(ContinuousCancellationError::Causal)?;
        self.state.markets.insert(code, candidate_market);
        #[cfg(feature = "simulation-diagnostics")]
        self.causal_snapshot(&code)
            .map_err(ContinuousCancellationError::Causal)?;
        self.remove_npc_order_lifecycle(account, &code, order_id);
        self.record_retail_order_canceled(account, code, order_id, order.qty);

        Ok(ContinuousCancellationFact {
            account,
            code,
            order_id,
            side: order.side,
            remaining_qty: order.qty,
        })
    }
}

#[cfg(feature = "simulation-diagnostics")]
impl ContinuousCancellationCause {
    fn termination(self) -> crate::diagnostics::causal::Termination {
        match self {
            #[cfg(test)]
            Self::Voluntary => crate::diagnostics::causal::Termination::Voluntary,
            Self::Expired => crate::diagnostics::causal::Termination::Expired,
        }
    }
}
