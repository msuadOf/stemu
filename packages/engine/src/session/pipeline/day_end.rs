//! 所有交易阶段共用的交易日终迁移；不负责另一套订单或结算编排。

use super::{event_collection::EventFact, EventStableKey, StepFatal};
use crate::{Event, GameSession};

pub(super) struct TradingDayEndTransition<'candidate> {
    candidate: &'candidate mut GameSession,
}

impl<'candidate> TradingDayEndTransition<'candidate> {
    pub(super) fn new(candidate: &'candidate mut GameSession) -> Self {
        Self { candidate }
    }

    pub(super) fn apply(mut self) -> Result<Vec<EventFact>, StepFatal> {
        // 在任何日界写入前冻结本股交易日语义；自然日经营不经此 open mask。
        let stock_days = self.candidate.stock_calendar_days()?;
        let open_stocks = stock_days
            .iter()
            .filter_map(|(&stock, day)| day.is_some().then_some(stock))
            .collect::<std::collections::BTreeSet<_>>();
        let session = &mut *self.candidate;
        // D5 runtime 形态：desk 簿权威（mirror/ledger 承载在途——清簿由
        // install 段的 world 日结在 session 日终迁移后执行）；旧簿与
        // ledger 的"日终无在途"校验只对旧管线形态生效。
        let runtime_shape = !session.state.desk_book_mirror.is_empty();
        if !runtime_shape
            && (session
                .state
                .markets
                .values()
                .any(|market| market.resting_order_count() != 0)
                || session.state.envelope_ledger.iter().next().is_some())
        {
            return Err(invariant("DayEnd retained a live order or envelope"));
        }
        if session.state.setup.t1_enabled {
            session.state.accounts.unlock_t1_for_stocks(&open_stocks);
        }
        session.on_etf_and_stabilization_day_end();
        self.sweep_owned_plans()?;
        let session = &mut *self.candidate;
        // 母单镜像已随执行腿唯一所有权删除（owner8）；日终不再清镜像，只清生命周期簿。
        super::quote_expiry::NpcOrderLifecycleBook::new(&mut session.state.npc_order_lifecycles)
            .clear();
        let closed_daily_candles = session.commit_active_daily_candles();
        session.state.day = session
            .state
            .day
            .checked_add(1)
            .ok_or_else(|| invariant("trading day overflow"))?;
        session.state.day_start_tick = session.state.tick;
        for (stock, history) in &mut session.state.market_minute_closes {
            if open_stocks.contains(stock) {
                history.clear();
            }
        }
        // B2：分钟K桶同步清空（desk roll_day 清桶的会话镜像对齐）。
        for (stock, bars) in &mut session.state.market_minute_bars {
            if open_stocks.contains(stock) {
                bars.clear();
            }
        }
        let event = Event::DayBoundary {
            seq: 0,
            day: session.state.day,
            closed_daily_candles,
        };
        Ok(vec![EventFact {
            key: EventStableKey::for_event(&event, 0),
            event,
        }])
    }

    fn sweep_owned_plans(&mut self) -> Result<(), StepFatal> {
        let stock_days = self.candidate.stock_calendar_days()?;
        let session = &mut *self.candidate;
        session
            .state
            .plans
            .end_trading_day_for_stocks(|code| {
                stock_days.get(&code).copied().ok_or_else(|| {
                    crate::plans::PlanError::SaveInconsistent {
                        detail: format!("日终计划缺本股 Calendar row：{code:?}"),
                    }
                })
            })
            .map_err(|error| invariant(&format!("日终计划迁移失败：{error}")))
    }
}

fn invariant(description: &str) -> StepFatal {
    StepFatal::InvariantViolation {
        description: description.to_owned(),
        location: "pipeline::day_end".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::pipeline::{
        Envelope, EnvelopeAudit, EnvelopeKey, EnvelopeLedger, FeeComponents,
    };
    use crate::{AccountId, Money, Order, OrderId, Position, Side, StockId};

    fn game() -> GameSession {
        let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
        setup.npcs.inst_count = 0;
        GameSession::new(setup, 700).unwrap()
    }

    #[test]
    fn day_end_rejects_each_live_book_mode_before_mutating_candidate_resources() {
        for mode in [
            crate::orderbook::MatchingMode::Auction,
            crate::orderbook::MatchingMode::Continuous,
        ] {
            let mut candidate = game();
            candidate
                .fixture_account_mut(&AccountId(0))
                .unwrap()
                .fixture_insert_position(
                    StockId(0),
                    Position::from_restored_parts(100, 100, 100_000, 0),
                );
            let market = candidate.state.markets.get_mut(&StockId(0)).unwrap();
            market.set_matching_mode(mode).unwrap();
            market
                .place(Order {
                    id: OrderId(1),
                    owner: AccountId(0),
                    side: Side::Buy,
                    price: Money::from_cents(900),
                    qty: 100,
                    original_qty: 100,
                    filled_qty: 0,
                    filled_value: Money::ZERO,
                    seq: 0,
                })
                .unwrap();
            let before = candidate.business_state_hash().unwrap();
            assert!(TradingDayEndTransition::new(&mut candidate)
                .apply()
                .is_err());
            assert_eq!(candidate.business_state_hash().unwrap(), before);
            assert_eq!(
                candidate.state.accounts[&AccountId(0)].positions()[&StockId(0)].t1_locked(),
                100
            );
        }
    }

    #[test]
    fn day_end_rejects_an_orphan_live_envelope_before_t1_unlock() {
        let mut candidate = game();
        candidate
            .fixture_account_mut(&AccountId(0))
            .unwrap()
            .fixture_insert_position(
                StockId(0),
                Position::from_restored_parts(100, 100, 100_000, 0),
            );
        let envelope = Envelope::tick_start_existing(
            EnvelopeKey {
                account: AccountId(0),
                stock: StockId(0),
                order: OrderId(1),
                side: Side::Sell,
            },
            Money::ZERO,
            100,
            EnvelopeAudit {
                limit: Money::from_cents(1_000),
                remaining_qty: 100,
                filled_qty: 0,
                filled_value: Money::ZERO,
                nominal: FeeComponents::ZERO,
                charged: FeeComponents::ZERO,
            },
        );
        candidate.state.envelope_ledger = EnvelopeLedger::new(0, [envelope]).unwrap();
        let before = candidate.business_state_hash().unwrap();
        assert!(TradingDayEndTransition::new(&mut candidate)
            .apply()
            .is_err());
        assert_eq!(candidate.business_state_hash().unwrap(), before);
    }

    #[test]
    fn day_end_transition_overflow_keeps_owned_partial_progress_without_touching_authority() {
        let mut authority = game();
        authority.state.day = u32::MAX;
        authority
            .fixture_account_mut(&AccountId(0))
            .unwrap()
            .fixture_insert_position(
                StockId(0),
                Position::from_restored_parts(100, 100, 100_000, 0),
            );
        authority.update_active_daily_candle(&StockId(0), Money::from_cents(1_000), 0);
        let before = authority.business_state_hash().unwrap();
        let history_before = authority.state.candle_book.histories()[&StockId(0)].len();
        let mut candidate = authority.clone_for_tick_shadow().unwrap();
        let error = TradingDayEndTransition::new(&mut candidate)
            .apply()
            .expect_err("day 溢出必须显式失败");
        assert!(
            matches!(error, StepFatal::InvariantViolation { description, .. } if description.contains("overflow"))
        );
        assert_eq!(candidate.state.day, u32::MAX);
        assert_eq!(
            candidate.state.accounts[&AccountId(0)].positions()[&StockId(0)].t1_locked(),
            0
        );
        assert!(candidate.state.candle_book.active().is_empty());
        assert_eq!(
            candidate.state.candle_book.histories()[&StockId(0)].len(),
            history_before + 1
        );
        assert_eq!(authority.business_state_hash().unwrap(), before);
    }

    #[test]
    fn day_end_transition_is_phase_independent_and_publishes_one_closed_candle_boundary() {
        for tick in [0, 2, 3, 7] {
            let mut setup = crate::session::npc_working_quote_tests::quote_setup(3);
            setup.ticks_per_day = 8;
            setup.closing_auction_ticks = 1;
            setup.npcs.inst_count = 0;
            let mut candidate = GameSession::new(setup, 701).unwrap();
            candidate.state.tick = tick;
            candidate.update_active_daily_candle(&StockId(0), Money::from_cents(1_000), 0);
            let facts = TradingDayEndTransition::new(&mut candidate)
                .apply()
                .unwrap();
            assert_eq!(facts.len(), 1);
            assert!(
                matches!(&facts[0].event, Event::DayBoundary { day: 1, closed_daily_candles, .. }
                if closed_daily_candles.len() == 1)
            );
            assert_eq!(candidate.state.day, 1);
            assert!(candidate.state.candle_book.active().is_empty());
        }
    }
}
