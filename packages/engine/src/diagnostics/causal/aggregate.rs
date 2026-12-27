use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod stock_clock_tests;

pub(super) fn seconds_between(end: CivilInstant, start: CivilInstant) -> i64 {
    end.date().days_since(start.date()) * 86_400 + i64::from(end.second_of_day())
        - i64::from(start.second_of_day())
}

impl CausalReport {
    pub fn from_facts(seed: u64, facts: &[CausalFact]) -> Result<Self, CausalError> {
        CausalReportBuilder::new(seed, facts).build_report()
    }
}

struct CausalReportBuilder<'a> {
    seed: u64,
    facts: &'a [CausalFact],
    orders: BTreeMap<OrderId, OrderLifecycle>,
    fills: BTreeSet<(OrderId, i64)>,
    information_delays: Vec<(u64, i64)>,
    market_volume: u64,
    unmatched_fills: BTreeMap<OrderId, (u64, i128)>,
}

impl<'a> CausalReportBuilder<'a> {
    fn new(seed: u64, facts: &'a [CausalFact]) -> Self {
        Self {
            seed,
            facts,
            orders: BTreeMap::new(),
            fills: BTreeSet::new(),
            information_delays: Vec::new(),
            market_volume: 0,
            unmatched_fills: BTreeMap::new(),
        }
    }

    fn consume_fact(&mut self, index: usize, fact: &CausalFact) -> Result<(), CausalError> {
        if fact.sequence != index as u64 {
            return Err(CausalError::Sequence(fact.sequence));
        }
        fact.validate_stock_clock()?;
        match &fact.kind {
            CausalFactKind::ObservationRestart => return Err(CausalError::RestoredObservation),
            CausalFactKind::Budget {
                available_cents,
                allocated_cents,
                ..
            } => {
                let sum = allocated_cents.iter().try_fold(0_i64, |sum, value| {
                    sum.checked_add(*value).ok_or(CausalError::Overflow)
                })?;
                if allocated_cents.iter().any(|value| *value < 0) || sum > *available_cents {
                    return Err(CausalError::Budget(fact.sequence));
                }
            }
            CausalFactKind::Submitted(origin) => self.accept_submission(fact, origin)?,
            CausalFactKind::Filled { .. } => self.accept_fill(fact)?,
            CausalFactKind::Terminated { .. } => self.accept_termination(fact)?,
            CausalFactKind::Acquisition {
                published,
                acquired,
                ..
            } => {
                let seconds = seconds_between(*acquired, *published);
                if seconds < 0 {
                    return Err(CausalError::Time(fact.sequence));
                }
                self.information_delays.push((fact.sequence, seconds));
            }
            CausalFactKind::Execution { .. } => self.reconcile_execution(fact)?,
            CausalFactKind::Quote(_) | CausalFactKind::Decision { .. } => {}
        }
        Ok(())
    }

    // consume_fact 已逐一校验前缀序号。直接按序号定位，避免每笔委托重扫全部历史。
    fn has_decision(facts: &[CausalFact], sequence: u64, owner: AccountId) -> bool {
        usize::try_from(sequence)
            .ok()
            .and_then(|index| facts.get(index))
            .is_some_and(|source| matches!(source.kind, CausalFactKind::Decision { account } if account == owner))
    }

    fn accept_submission(
        &mut self,
        fact: &CausalFact,
        origin: &OrderOrigin,
    ) -> Result<(), CausalError> {
        if let Some(decision) = origin.decision {
            if decision >= fact.sequence
                || !Self::has_decision(self.facts, decision, origin.account)
            {
                return Err(CausalError::OrderMismatch(origin.order));
            }
        }
        if self.orders.contains_key(&origin.order) {
            return Err(CausalError::DuplicateOrder(origin.order));
        }
        self.orders.insert(
            origin.order,
            OrderLifecycle {
                origin: origin.clone(),
                submitted_at: fact.time,
                source_sequence: fact.sequence,
                filled_qty: 0,
                active_qty: 0,
                passive_qty: 0,
                auction_qty: 0,
                canceled_qty: 0,
                aborted_qty: 0,
                open_qty: origin.qty,
                terminal_reason: None,
                lifetime_market_minutes: None,
                lifetime_civil_seconds: None,
                censored_reason: Some("still_open_at_observation_end"),
                filled_value: 0,
            },
        );
        Ok(())
    }

    fn accept_fill(&mut self, fact: &CausalFact) -> Result<(), CausalError> {
        let CausalFactKind::Filled {
            order,
            account,
            code,
            qty,
            value_before,
            gross,
        } = &fact.kind
        else {
            unreachable!("accept_fill 仅接收 Filled fact");
        };

        let row = self
            .orders
            .get_mut(order)
            .ok_or(CausalError::OrderMismatch(*order))?;
        if row.origin.account != *account || row.origin.code != *code {
            return Err(CausalError::OrderMismatch(*order));
        }
        if *qty == 0
            || !self.fills.insert((*order, *value_before))
            || row.filled_value != *value_before
            || *gross <= 0
        {
            return Err(CausalError::FillMismatch(*order));
        }
        row.filled_value = row
            .filled_value
            .checked_add(*gross)
            .ok_or(CausalError::Overflow)?;
        row.filled_qty = row
            .filled_qty
            .checked_add(*qty)
            .ok_or(CausalError::Overflow)?;
        row.open_qty = row
            .open_qty
            .checked_sub(*qty)
            .ok_or(CausalError::Conservation(*order))?;
        let pending = self.unmatched_fills.entry(*order).or_insert((0, 0));
        pending.0 = pending
            .0
            .checked_add(*qty)
            .ok_or(CausalError::Overflow)?;
        pending.1 = pending
            .1
            .checked_add(i128::from(*gross))
            .ok_or(CausalError::Overflow)?;
        row.finish_lifecycle(fact)?;
        Ok(())
    }

    fn accept_termination(&mut self, fact: &CausalFact) -> Result<(), CausalError> {
        let CausalFactKind::Terminated {
            order,
            account,
            code,
            qty,
            reason,
        } = &fact.kind
        else {
            unreachable!("accept_termination 仅接收 Terminated fact");
        };

        let row = self
            .orders
            .get_mut(order)
            .ok_or(CausalError::OrderMismatch(*order))?;
        if row.origin.account != *account || row.origin.code != *code {
            return Err(CausalError::OrderMismatch(*order));
        }
        if let Termination::RetailReview { decision, .. } = reason {
            if *decision <= row.source_sequence
                || *decision >= fact.sequence
                || !Self::has_decision(self.facts, *decision, *account)
            {
                return Err(CausalError::OrderMismatch(*order));
            }
        }
        if row.open_qty != *qty || row.open_qty == 0 {
            return Err(CausalError::Conservation(*order));
        }
        match reason {
            Termination::Aborted => row.aborted_qty = *qty,
            Termination::RetailReview { .. }
            | Termination::Voluntary
            | Termination::Reprice
            | Termination::Expired
            | Termination::DayEnd
            | Termination::SelfCross
            | Termination::MarketRemainder => row.canceled_qty = *qty,
        }
        row.open_qty = 0;
        row.terminal_reason = Some(*reason);
        row.finish_lifecycle(fact)?;
        Ok(())
    }

    fn reconcile_execution(&mut self, fact: &CausalFact) -> Result<(), CausalError> {
        let CausalFactKind::Execution {
            qty,
            maker,
            taker,
            code,
            price_cents,
            side,
            ..
        } = &fact.kind
        else {
            unreachable!("reconcile_execution 仅接收 Execution fact");
        };

        if *qty == 0 || *price_cents <= 0 || maker == taker {
            return Err(CausalError::ExecutionMismatch);
        }
        let maker_row = self
            .orders
            .get(maker)
            .ok_or(CausalError::OrderMismatch(*maker))?;
        let taker_row = self
            .orders
            .get(taker)
            .ok_or(CausalError::OrderMismatch(*taker))?;
        // ADR-0042：maker 恒为卖腿、taker 恒为买腿。竞价没有主动方，也须核对腿方向。
        if maker_row.origin.side != Side::Sell || taker_row.origin.side != Side::Buy {
            return Err(CausalError::ExecutionMismatch);
        }
        for id in [maker, taker] {
            let row = self
                .orders
                .get_mut(id)
                .ok_or(CausalError::OrderMismatch(*id))?;
            if row.origin.code != *code {
                return Err(CausalError::OrderMismatch(*id));
            }
            let volume = match side {
                None => &mut row.auction_qty,
                Some(active) if *active == row.origin.side => &mut row.active_qty,
                Some(_) => &mut row.passive_qty,
            };
            *volume = volume.checked_add(*qty).ok_or(CausalError::Overflow)?;
            let pending = self
                .unmatched_fills
                .get_mut(id)
                .ok_or(CausalError::ExecutionMismatch)?;
            pending.0 = pending
                .0
                .checked_sub(*qty)
                .ok_or(CausalError::ExecutionMismatch)?;
            pending.1 -= i128::from(*price_cents) * i128::from(*qty);
        }
        self.market_volume = self
            .market_volume
            .checked_add(*qty)
            .ok_or(CausalError::Overflow)?;
        Ok(())
    }

    fn build_report(mut self) -> Result<CausalReport, CausalError> {
        let facts = self.facts;
        for (index, fact) in facts.iter().enumerate() {
            self.consume_fact(index, fact)?;
        }
        let Self {
            seed,
            orders,
            information_delays,
            market_volume,
            unmatched_fills,
            ..
        } = self;
        if unmatched_fills.values().any(|pending| *pending != (0, 0)) {
            return Err(CausalError::ExecutionMismatch);
        }
        let sum = |project: fn(&OrderLifecycle) -> u64| {
            orders.values().try_fold(0_u64, |total, row| {
                total.checked_add(project(row)).ok_or(CausalError::Overflow)
            })
        };
        let submitted_qty = sum(|row| row.origin.qty)?;
        let filled_qty = sum(|row| row.filled_qty)?;
        let canceled_qty = sum(|row| row.canceled_qty)?;
        let aborted_qty = sum(|row| row.aborted_qty)?;
        let open_qty = sum(|row| row.open_qty)?;
        let accounted = filled_qty
            .checked_add(canceled_qty)
            .and_then(|value| value.checked_add(aborted_qty))
            .and_then(|value| value.checked_add(open_qty))
            .ok_or(CausalError::Overflow)?;
        if accounted != submitted_qty {
            return Err(CausalError::ExecutionMismatch);
        }
        if market_volume.checked_mul(2).ok_or(CausalError::Overflow)? != filled_qty {
            return Err(CausalError::ExecutionMismatch);
        }
        let (direction_persistence, impacts, recoveries) = microstructure::analyze(facts)?;
        Ok(CausalReport {
            seed,
            submitted_qty,
            filled_qty,
            canceled_qty,
            aborted_qty,
            open_qty,
            filled_submitted_ratio: (submitted_qty > 0)
                .then(|| filled_qty as f64 / submitted_qty as f64),
            ratio_absent_reason: (submitted_qty == 0).then_some("no_submissions"),
            orders: orders.into_values().collect(),
            information_delays,
            direction_persistence,
            direction_absent_reason: direction_persistence
                .is_none()
                .then_some("fewer_than_two_active_fills_per_stock"),
            impacts,
            recoveries,
            observation_end: facts.last().map(|fact| fact.time),
        })
    }
}

impl OrderLifecycle {
    fn finish_lifecycle(&mut self, fact: &CausalFact) -> Result<(), CausalError> {
        let row = self;
        if row.open_qty == 0 {
            fact.time
                .market_minute
                .checked_sub(row.submitted_at.market_minute)
                .ok_or(CausalError::Time(fact.sequence))?;
            row.lifetime_market_minutes = Some(
                fact.time
                    .stock_minutes(row.origin.code, fact.sequence)?
                    .checked_sub(
                        row.submitted_at
                            .stock_minutes(row.origin.code, row.source_sequence)?,
                    )
                    .ok_or(CausalError::Time(fact.sequence))?,
            );
            let seconds = seconds_between(fact.time.civil, row.submitted_at.civil);
            if seconds < 0 {
                return Err(CausalError::Time(fact.sequence));
            }
            row.lifetime_civil_seconds = Some(seconds);
            row.censored_reason = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time() -> FactTime {
        FactTime {
            phase: crate::TradingPhase::Continuous,
            market_minute: 1,
            stock_clock: None,
            civil: CivilInstant::new(crate::CivilDate::from_ymd(2030, 1, 1).unwrap(), 1).unwrap(),
        }
    }

    fn origin(order: u64, side: Side) -> OrderOrigin {
        OrderOrigin {
            order: OrderId(order),
            account: AccountId(order),
            code: StockId(1),
            company: None,
            plan: None,
            decision: None,
            motive: None,
            side,
            qty: 100,
        }
    }

    fn facts(kinds: Vec<CausalFactKind>) -> Vec<CausalFact> {
        kinds
            .into_iter()
            .enumerate()
            .map(|(sequence, kind)| CausalFact {
                sequence: sequence as u64,
                time: FactTime {
                    stock_clock: kind.stock_code().map(|code| StockFactClock {
                        code,
                        completed_minutes: 1,
                    }),
                    ..time()
                },
                kind,
            })
            .collect()
    }

    fn bilateral_fill_facts() -> Vec<CausalFact> {
        let code = StockId(1);
        let quote = Quote {
            code: code.clone(),
            bid_cents: Some(990),
            ask_cents: Some(1_010),
            bid_depth: 100,
            ask_depth: 100,
        };
        facts(vec![
            CausalFactKind::Submitted(origin(1, Side::Sell)),
            CausalFactKind::Submitted(origin(2, Side::Buy)),
            CausalFactKind::Filled {
                order: OrderId(1),
                account: AccountId(1),
                code: code.clone(),
                qty: 100,
                value_before: 0,
                gross: 100_000,
            },
            CausalFactKind::Filled {
                order: OrderId(2),
                account: AccountId(2),
                code: code.clone(),
                qty: 100,
                value_before: 0,
                gross: 100_000,
            },
            CausalFactKind::Execution {
                code,
                maker: OrderId(1),
                taker: OrderId(2),
                side: Some(Side::Buy),
                qty: 100,
                price_cents: 1_000,
                before: quote,
            },
        ])
    }

    #[test]
    fn execution_roles_follow_incoming_side_and_auction_has_no_aggressor() {
        for (side, seller, buyer) in [
            (Some(Side::Buy), [0, 100, 0], [100, 0, 0]),
            (Some(Side::Sell), [100, 0, 0], [0, 100, 0]),
            (None, [0, 0, 100], [0, 0, 100]),
        ] {
            let mut facts = bilateral_fill_facts();
            if let CausalFactKind::Execution { side: actual, .. } = &mut facts[4].kind {
                *actual = side;
            }
            let report = CausalReport::from_facts(7, &facts).unwrap();
            for (row, expected) in report.orders.iter().zip([seller, buyer]) {
                let json = serde_json::to_value(row).unwrap();
                for (key, qty) in ["active_qty", "passive_qty", "auction_qty"]
                    .into_iter()
                    .zip(expected)
                {
                    assert_eq!(
                        json[key],
                        qty.to_string(),
                        "订单 {:?} 的 {key}",
                        row.origin.order
                    );
                }
            }
        }
    }

    #[test]
    fn auction_rejects_swapped_seller_and_buyer_even_without_active_side() {
        let mut facts = bilateral_fill_facts();
        if let CausalFactKind::Execution {
            maker, taker, side, ..
        } = &mut facts[4].kind
        {
            *side = None;
            std::mem::swap(maker, taker);
        }
        assert_eq!(
            CausalReport::from_facts(7, &facts).unwrap_err(),
            CausalError::ExecutionMismatch
        );
    }

    #[test]
    fn retail_review_cannot_borrow_the_submission_decision() {
        let mut order = origin(1, Side::Buy);
        order.decision = Some(0);
        let facts = facts(vec![
            CausalFactKind::Decision {
                account: order.account,
            },
            CausalFactKind::Submitted(order.clone()),
            CausalFactKind::Terminated {
                order: order.order,
                account: order.account,
                code: order.code,
                qty: 100,
                reason: Termination::RetailReview {
                    decision: 0,
                    reason: crate::behavior::DecisionReason::PositionRisk,
                },
            },
        ]);
        assert_eq!(
            CausalReport::from_facts(7, &facts).unwrap_err(),
            CausalError::OrderMismatch(order.order)
        );
    }

    #[test]
    fn retail_review_records_a_fresh_decision_and_keeps_original_order_reason() {
        let mut order = origin(1, Side::Buy);
        order.decision = Some(0);
        order.motive = Some(OrderMotive::Retail {
            style: crate::strategy::RetailStyle::DipBuyer,
            action: crate::behavior::PositionAction::TryBuy,
            reason: crate::behavior::DecisionReason::Pullback,
        });
        let reason = Termination::RetailReview {
            decision: 2,
            reason: crate::behavior::DecisionReason::PositionRisk,
        };
        let facts = facts(vec![
            CausalFactKind::Decision {
                account: order.account,
            },
            CausalFactKind::Submitted(order.clone()),
            CausalFactKind::Decision {
                account: order.account,
            },
            CausalFactKind::Terminated {
                order: order.order,
                account: order.account,
                code: order.code,
                qty: 100,
                reason,
            },
        ]);
        let report = CausalReport::from_facts(7, &facts).unwrap();
        assert_eq!(report.orders[0].origin, order);
        assert_eq!(report.orders[0].terminal_reason, Some(reason));
        assert_eq!(report.canceled_qty, 100);
    }

    #[test]
    fn report_builder_reconciles_bilateral_gross_and_missing_quote_reason() {
        let mut facts = bilateral_fill_facts();
        let report = CausalReport::from_facts(7, &facts).unwrap();
        assert_eq!(
            (report.submitted_qty, report.filled_qty, report.open_qty),
            (200, 200, 0)
        );
        assert_eq!(
            report.impacts[0].absent_reason,
            Some("no_post_execution_valid_quote_before_observation_end")
        );
        if let CausalFactKind::Execution { price_cents, .. } = &mut facts[4].kind {
            *price_cents += 1;
        }
        assert_eq!(
            CausalReport::from_facts(7, &facts).unwrap_err(),
            CausalError::ExecutionMismatch
        );
    }

    #[test]
    fn report_builder_rejects_duplicate_fill_and_preserves_partial_overfill_projection() {
        let mut facts = bilateral_fill_facts();
        facts.insert(3, facts[2].clone());
        for (index, fact) in facts.iter_mut().enumerate() {
            fact.sequence = index as u64;
        }
        assert_eq!(
            CausalReport::from_facts(7, &facts).unwrap_err(),
            CausalError::FillMismatch(OrderId(1))
        );
        let mut facts = bilateral_fill_facts();
        if let CausalFactKind::Filled { qty, .. } = &mut facts[2].kind {
            *qty = 101;
        }
        let mut builder = CausalReportBuilder::new(7, &facts);
        builder.consume_fact(0, &facts[0]).unwrap();
        builder.consume_fact(1, &facts[1]).unwrap();
        assert_eq!(
            builder.consume_fact(2, &facts[2]),
            Err(CausalError::Conservation(OrderId(1)))
        );
        assert_eq!(builder.orders[&OrderId(1)].filled_qty, 101);
        assert_eq!(builder.orders[&OrderId(1)].filled_value, 100_000);
        assert_eq!(builder.orders[&OrderId(1)].open_qty, 100);
    }

    #[test]
    fn report_builder_rejects_terminal_market_or_civil_time_regression() {
        for regress_market in [true, false] {
            let mut facts = facts(vec![
                CausalFactKind::Submitted(origin(1, Side::Buy)),
                CausalFactKind::Terminated {
                    order: OrderId(1),
                    account: AccountId(1),
                    code: StockId(1),
                    qty: 100,
                    reason: Termination::DayEnd,
                },
            ]);
            if regress_market {
                facts[1].time.market_minute = 0;
            } else {
                facts[1].time.civil =
                    CivilInstant::new(crate::CivilDate::from_ymd(2030, 1, 1).unwrap(), 0).unwrap();
            }
            assert_eq!(
                CausalReport::from_facts(7, &facts).unwrap_err(),
                CausalError::Time(1)
            );
        }
    }

    #[test]
    fn report_builder_keeps_sequence_and_budget_error_precedence() {
        let mut fact = CausalFact {
            sequence: 1,
            time: time(),
            kind: CausalFactKind::Budget {
                account: AccountId(1),
                available_cents: 0,
                allocated_cents: vec![1],
            },
        };
        assert_eq!(
            CausalReport::from_facts(7, &[fact.clone()]).unwrap_err(),
            CausalError::Sequence(1)
        );
        fact.sequence = 0;
        assert_eq!(
            CausalReport::from_facts(7, &[fact]).unwrap_err(),
            CausalError::Budget(0)
        );
    }

    #[test]
    fn report_builder_absence_and_restore_are_explicit() {
        let report = CausalReport::from_facts(7, &[]).unwrap();
        assert_eq!(report.filled_submitted_ratio, None);
        assert_eq!(report.ratio_absent_reason, Some("no_submissions"));
        assert_eq!(report.observation_end, None);
        let fact = CausalFact {
            sequence: 0,
            time: time(),
            kind: CausalFactKind::ObservationRestart,
        };
        assert_eq!(
            CausalReport::from_facts(7, &[fact]).unwrap_err(),
            CausalError::RestoredObservation
        );
    }
}
