use std::collections::BTreeMap;

use engine::{
    decide_retail_position, decide_retail_position_with_experience, AccountRiskObservation,
    BehaviorMarketObservation, DecisionReason, EqualWeightMarketObservation, HorizonReturn,
    MarketView, Money, PositionAction, PositionRiskObservation, PositionView, PricePathObservation,
    PriorRangeObservation, RetailExperienceState, RetailStyle, Rng, SelfView, StockId, StockView,
    Strategy, StrategyData, ZiNoiseStrategy,
};

struct FixedRng {
    value: f64,
    index: u32,
}

impl Rng for FixedRng {
    fn next_f64(&mut self) -> f64 {
        self.value
    }

    fn next_range_u32(&mut self, lo: u32, hi: u32) -> u32 {
        if hi <= lo {
            lo
        } else {
            lo + self.index.min(hi - lo - 1)
        }
    }
}

fn horizon(span: u16, value: Option<f64>) -> HorizonReturn {
    HorizonReturn {
        requested_span: span,
        available_span: value.map_or(0, |_| span),
        return_ratio: value,
    }
}

fn path(thirty_minute: Option<f64>, five_day: Option<f64>) -> PricePathObservation {
    PricePathObservation {
        one_minute: horizon(1, Some(0.0)),
        thirty_minute: horizon(30, thirty_minute),
        intraday: horizon(120, thirty_minute),
        five_day: horizon(5, five_day),
        twenty_day: horizon(20, None),
        one_hundred_twenty_day: horizon(120, None),
        two_hundred_fifty_day: horizon(250, None),
        prior_thirty_minute_range: None,
    }
}

fn prior_range(broke_above: bool, broke_below: bool) -> PriorRangeObservation {
    assert_ne!(broke_above, broke_below);
    PriorRangeObservation {
        // `BehaviorScenario::from_paths` 的权威当前价是 1000；两种测试输入均保持
        // high/low 与 current 的真实大小关系，而不是手写矛盾的 breakout 标志。
        high: Money::from_cents(if broke_above { 990 } else { 1_050 }),
        low: Money::from_cents(if broke_below { 1_010 } else { 950 }),
        distance_from_high: if broke_above {
            0.010_101_010_1
        } else {
            -0.047_619_047_6
        },
        distance_from_low: if broke_below {
            -0.009_900_990_1
        } else {
            0.052_631_578_9
        },
        rebound_from_low: if broke_below {
            -0.009_900_990_1
        } else {
            0.052_631_578_9
        },
        broke_above,
        broke_below,
    }
}

/// 同一代码集合派生的行情和行为观测由场景共同拥有。
struct BehaviorScenario {
    market: MarketView,
    observations: BehaviorMarketObservation,
}

impl BehaviorScenario {
    fn from_paths(
        paths: impl IntoIterator<Item = (StockId, PricePathObservation)>,
        decline_fraction: f64,
    ) -> Self {
        let price_paths: BTreeMap<_, _> = paths.into_iter().collect();
        let stocks = price_paths
            .keys()
            .map(|code| {
                (
                    *code,
                    StockView {
                        best_bid: Some(Money::from_cents(999)),
                        best_ask: Some(Money::from_cents(1_001)),
                        last_price: Money::from_cents(1_000),
                        max_buy_price: Money::from_cents(1_100),
                        daily_upper_limit: Money::from_cents(1_100),
                        daily_lower_limit: Money::ZERO,
                        min_sell_price: Money::from_cents(900),
                        // 故意保持横盘：散户目标仓位判断不得再用 tick 数冒充 30 分钟。
                        recent_prices: vec![Money::from_cents(1_000); 20],
                        recent_market_minute_prices: vec![],
                        relative_volume: 1.0,
                        order_book_imbalance: 0.0,
                        limit_seal_ratio: 0.0,
                    },
                )
            })
            .collect();
        Self {
            market: MarketView {
                stocks,
                tick: 500,
                market_minute: 0,
            },
            observations: BehaviorMarketObservation {
                price_paths,
                thirty_minute_market: EqualWeightMarketObservation {
                    total_stock_count: 10,
                    observed_stock_count: 10,
                    equal_weight_return: Some(-0.03 * decline_fraction),
                    advance_fraction: Some(1.0 - decline_fraction),
                    decline_fraction: Some(decline_fraction),
                    unchanged_fraction: Some(0.0),
                },
            },
        }
    }

    /// 同时更新市场宽度覆盖与收益；涨跌家数比例沿用构造时的显式输入。
    fn set_market_breadth(
        &mut self,
        total: usize,
        observed: usize,
        equal_weight_return: Option<f64>,
    ) {
        assert!(observed <= total, "observed stock count exceeds total");
        let breadth = &mut self.observations.thirty_minute_market;
        breadth.total_stock_count = total;
        breadth.observed_stock_count = observed;
        breadth.equal_weight_return = equal_weight_return;
    }

    fn market(&self) -> &MarketView {
        &self.market
    }
    fn observations(&self) -> &BehaviorMarketObservation {
        &self.observations
    }
}

#[test]
fn behavior_scenario_keeps_stock_paths_and_breadth_inputs_together() {
    let codes = [StockId(0), StockId(1)];
    let mut scenario = BehaviorScenario::from_paths(
        codes
            .iter()
            .cloned()
            .map(|code| (code, path(Some(-0.03), Some(0.01)))),
        0.3,
    );
    assert_eq!(
        scenario.market().stocks.keys().collect::<Vec<_>>(),
        scenario
            .observations()
            .price_paths
            .keys()
            .collect::<Vec<_>>()
    );
    let breadth = &scenario.observations().thirty_minute_market;
    assert_eq!(breadth.decline_fraction, Some(0.3));
    assert_eq!(breadth.advance_fraction, Some(0.7));
    assert_eq!(breadth.unchanged_fraction, Some(0.0));
    scenario.set_market_breadth(3, 2, Some(0.01));
    let breadth = &scenario.observations().thirty_minute_market;
    assert_eq!(
        (breadth.total_stock_count, breadth.observed_stock_count),
        (3, 2)
    );
    assert_eq!(breadth.equal_weight_return, Some(0.01));
    assert_eq!(breadth.decline_fraction, Some(0.3));
    assert_eq!(breadth.advance_fraction, Some(0.7));
    assert_eq!(breadth.unchanged_fraction, Some(0.0));
}

fn own_and_risk(
    code: &StockId,
    qty: u32,
    sellable_qty: u32,
    pnl: f64,
    equity_weight: f64,
) -> (SelfView, AccountRiskObservation) {
    let own = SelfView {
        cash: Money::from_cents(10_000_000),
        positions: [(
            *code,
            PositionView {
                qty: u64::from(qty),
                sellable_qty: u64::from(sellable_qty),
                cost_price: Some(Money::from_cents((1_000.0 / (1.0 + pnl)).round() as i64)),
            },
        )]
        .into(),
    };
    let risk = AccountRiskObservation {
        equity: Money::from_cents(10_000_000),
        return_from_reference: None,
        drawdown_from_peak: None,
        positions: [(
            *code,
            PositionRiskObservation {
                market_value: Money::from_cents(i64::from(qty) * 1_000),
                unrealized_return: Some(pnl),
                equity_weight: Some(equity_weight),
                drawdown_from_position_peak: None,
            },
        )]
        .into(),
    };
    (own, risk)
}

fn no_position() -> (SelfView, AccountRiskObservation) {
    (
        SelfView {
            cash: Money::from_cents(10_000_000),
            positions: BTreeMap::new(),
        },
        AccountRiskObservation {
            equity: Money::from_cents(10_000_000),
            return_from_reference: None,
            drawdown_from_peak: None,
            positions: BTreeMap::new(),
        },
    )
}

fn strategy() -> StrategyData {
    let mut strategy = StrategyData::retail(1.0, 500, 0.5);
    strategy.stop_loss_threshold = 0.05;
    strategy.take_profit_threshold = 0.08;
    strategy.dip_threshold = 0.02;
    strategy.position_step_bp = 1_000;
    strategy
}

#[test]
fn a_retailer_can_add_to_an_eighty_percent_position() {
    let code = StockId(0);
    let mut scenario = BehaviorScenario::from_paths(
        (101..106).map(|suffix| (StockId((suffix - 101) as u32), path(Some(0.03), Some(0.03)))),
        0.0,
    );
    scenario.set_market_breadth(5, 5, Some(0.03));
    let (mut own, risk) = own_and_risk(&code, 8_000, 8_000, 0.0, 0.80);
    own.cash = Money::from_cents(2_000_000);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Momentum,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Add);
    assert_eq!(decision.target_position_fraction, 0.90);
    assert_eq!(decision.desired_delta_shares, 1_000);
}

#[test]
fn unrelated_market_stocks_do_not_change_a_retailers_target() {
    let code = StockId(0);
    let (mut own, risk) = own_and_risk(&code, 2_000, 2_000, 0.0, 0.20);
    own.cash = Money::from_cents(8_000_000);

    for stock_count in [1, 2, 5] {
        let mut scenario = BehaviorScenario::from_paths(
            (101..101 + stock_count)
                .map(|suffix| (StockId((suffix - 101) as u32), path(Some(0.03), Some(0.03)))),
            0.0,
        );
        scenario.set_market_breadth(stock_count as usize, stock_count as usize, Some(0.03));
        let decision = decide_retail_position(
            &strategy(),
            RetailStyle::Momentum,
            scenario.market(),
            &own,
            scenario.observations(),
            &risk,
            &mut FixedRng {
                value: 0.0,
                index: 0,
            },
        );

        assert_eq!(decision.action, PositionAction::Add);
        assert_eq!(decision.code.as_ref(), Some(&code));
        assert_eq!(
            decision.target_position_fraction, 0.30,
            "{stock_count} stocks"
        );
        assert_eq!(decision.desired_delta_shares, 1_000, "{stock_count} stocks");
    }
}

#[test]
fn position_risk_is_evaluated_after_a_deep_loss_goes_flat() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(-0.10)))], 0.3);
    let (own, risk) = own_and_risk(&code, 1_000, 1_000, -0.10, 0.10);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.9,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Exit);
    assert_eq!(decision.reason, DecisionReason::PositionRisk);
    assert_eq!(decision.desired_delta_shares, -1_000);
}

#[test]
fn same_deep_loss_can_be_held_by_a_long_term_person() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.002), Some(-0.10)))], 0.3);
    let (own, risk) = own_and_risk(&code, 1_000, 1_000, -0.10, 0.10);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::LongTerm,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.9,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Hold);
    assert_eq!(decision.reason, DecisionReason::PositionRisk);
    assert_eq!(decision.desired_delta_shares, 0);
    assert_eq!(decision.executable_delta_shares, 0);
}

#[test]
fn long_term_style_still_has_a_small_chance_to_reduce_a_deep_loss() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(-0.10)))], 0.3);
    let (own, risk) = own_and_risk(&code, 1_000, 1_000, -0.10, 0.10);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::LongTerm,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.99,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Reduce);
    assert_eq!(decision.reason, DecisionReason::PositionRisk);
    assert!(decision.desired_delta_shares < 0);
    assert!(decision.executable_delta_shares < 0);
}

#[test]
fn risk_intent_respects_t1_before_execution() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.001), Some(-0.10)))], 0.8);
    let (own, risk) = own_and_risk(&code, 1_000, 0, -0.10, 0.60);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Exit);
    assert_eq!(decision.reason, DecisionReason::T1Locked);
    assert_eq!(decision.target_position_fraction, 0.0);
    assert_eq!(decision.desired_delta_shares, -1_000);
    assert_eq!(decision.executable_delta_shares, 0);
}

#[test]
fn account_drawdown_reduces_a_panic_retailer_even_without_a_single_stock_stop_loss() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, mut risk) = own_and_risk(&code, 1_000, 1_000, 0.0, 0.60);
    // 单股本身未亏损；触发来源只能是账户相对其权威历史净值峰值的回撤。
    risk.drawdown_from_peak = Some(-0.12);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.code.as_ref(), Some(&code));
    assert_eq!(decision.action, PositionAction::Exit);
    assert_eq!(decision.reason, DecisionReason::AccountDrawdown);
    assert_eq!(decision.desired_delta_shares, -1_000);
    assert_eq!(decision.executable_delta_shares, -1_000);
}

#[test]
fn account_drawdown_can_still_be_held_by_a_long_term_retailer() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, mut risk) = own_and_risk(&code, 1_000, 1_000, 0.0, 0.60);
    risk.drawdown_from_peak = Some(-0.12);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::LongTerm,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Hold);
    assert_eq!(decision.reason, DecisionReason::AccountDrawdown);
    assert_eq!(decision.desired_delta_shares, 0);
}

#[test]
fn account_drawdown_keeps_the_sell_intent_when_t1_locks_the_position() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, mut risk) = own_and_risk(&code, 1_000, 0, 0.0, 0.60);
    risk.drawdown_from_peak = Some(-0.12);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Exit);
    assert_eq!(decision.reason, DecisionReason::T1Locked);
    assert_eq!(decision.desired_delta_shares, -1_000);
    assert_eq!(decision.executable_delta_shares, 0);
}

#[test]
fn account_drawdown_uses_the_smaller_stock_code_to_break_equal_weight_ties() {
    let lower_code = StockId(0);
    let higher_code = StockId(1);
    let scenario = BehaviorScenario::from_paths(
        [
            (lower_code, path(Some(0.0), Some(0.0))),
            (higher_code, path(Some(0.0), Some(0.0))),
        ],
        0.2,
    );
    let own = SelfView {
        cash: Money::from_cents(10_000_000),
        positions: [
            (
                lower_code,
                PositionView {
                    qty: 1_000,
                    sellable_qty: 1_000,
                    cost_price: Some(Money::from_cents(1_000)),
                },
            ),
            (
                higher_code,
                PositionView {
                    qty: 1_000,
                    sellable_qty: 1_000,
                    cost_price: Some(Money::from_cents(1_000)),
                },
            ),
        ]
        .into(),
    };
    let risk = AccountRiskObservation {
        equity: Money::from_cents(10_000_000),
        return_from_reference: None,
        drawdown_from_peak: Some(-0.12),
        positions: [
            (
                lower_code,
                PositionRiskObservation {
                    market_value: Money::from_cents(1_000_000),
                    unrealized_return: Some(0.0),
                    equity_weight: Some(0.50),
                    drawdown_from_position_peak: None,
                },
            ),
            (
                higher_code,
                PositionRiskObservation {
                    market_value: Money::from_cents(1_000_000),
                    unrealized_return: Some(0.0),
                    equity_weight: Some(0.50),
                    drawdown_from_position_peak: None,
                },
            ),
        ]
        .into(),
    };

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.code.as_ref(), Some(&lower_code));
    assert_eq!(decision.action, PositionAction::Exit);
    assert_eq!(decision.reason, DecisionReason::AccountDrawdown);
}

#[test]
#[should_panic(expected = "invalid equity weight")]
fn account_drawdown_rejects_a_non_finite_held_weight() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, mut risk) = own_and_risk(&code, 1_000, 1_000, 0.0, 0.60);
    risk.drawdown_from_peak = Some(-0.12);
    risk.positions.get_mut(&code).unwrap().equity_weight = Some(f64::NAN);

    let _ = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
}

#[test]
fn momentum_can_buy_a_volume_confirmed_breakout_of_the_prior_market_range() {
    let code = StockId(0);
    let mut price_path = path(Some(0.0), Some(0.0));
    price_path.prior_thirty_minute_range = Some(prior_range(true, false));
    let scenario = BehaviorScenario::from_paths([(code, price_path)], 0.2);
    let (own, risk) = no_position();

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Momentum,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::TryBuy);
    assert_eq!(decision.reason, DecisionReason::RangeBreakout);
    assert!(decision.desired_delta_shares > 0);
}

#[test]
fn dip_buyer_can_try_a_small_order_after_a_prior_range_breakdown() {
    let code = StockId(0);
    let mut price_path = path(Some(0.0), Some(0.0));
    price_path.prior_thirty_minute_range = Some(prior_range(false, true));
    let scenario = BehaviorScenario::from_paths([(code, price_path)], 0.2);
    let (own, risk) = no_position();

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::TryBuy);
    assert_eq!(decision.reason, DecisionReason::RangeBreakdown);
    assert!(decision.desired_delta_shares > 0);
}

#[test]
fn momentum_range_breakdown_keeps_the_sell_intent_when_t1_locks_the_position() {
    let code = StockId(0);
    let mut price_path = path(Some(0.0), Some(0.0));
    price_path.prior_thirty_minute_range = Some(prior_range(false, true));
    let scenario = BehaviorScenario::from_paths(
        [
            (code, price_path),
            (StockId(1), path(Some(0.0), Some(0.0))),
            (StockId(2), path(Some(0.0), Some(0.0))),
        ],
        0.2,
    );
    let (own, mut risk) = own_and_risk(&code, 1_000, 0, 0.0, 0.60);
    // 以账户净值把减半后的目标比例换算成少于当前 1000 股的数量，形成真实减仓意图。
    risk.equity = Money::from_cents(1_000_000);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Momentum,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Reduce);
    assert_eq!(decision.reason, DecisionReason::T1Locked);
    assert!(decision.desired_delta_shares < 0);
    assert_eq!(decision.executable_delta_shares, 0);
}

#[test]
fn sellable_risk_is_handled_before_a_more_severe_t1_locked_position() {
    let locked = StockId(0);
    let sellable = StockId(1);
    let scenario = BehaviorScenario::from_paths(
        [
            (locked, path(Some(0.0), Some(-0.20))),
            (sellable, path(Some(0.0), Some(-0.10))),
        ],
        0.3,
    );
    let own = SelfView {
        cash: Money::from_cents(10_000_000),
        positions: [
            (
                locked,
                PositionView {
                    qty: 1_000,
                    sellable_qty: 0,
                    cost_price: Some(Money::from_cents(1_250)),
                },
            ),
            (
                sellable,
                PositionView {
                    qty: 1_000,
                    sellable_qty: 1_000,
                    cost_price: Some(Money::from_cents(1_111)),
                },
            ),
        ]
        .into(),
    };
    let risk = AccountRiskObservation {
        equity: Money::from_cents(10_000_000),
        return_from_reference: None,
        drawdown_from_peak: None,
        positions: [
            (
                locked,
                PositionRiskObservation {
                    market_value: Money::from_cents(1_000_000),
                    unrealized_return: Some(-0.20),
                    equity_weight: Some(0.10),
                    drawdown_from_position_peak: None,
                },
            ),
            (
                sellable,
                PositionRiskObservation {
                    market_value: Money::from_cents(1_000_000),
                    unrealized_return: Some(-0.10),
                    equity_weight: Some(0.10),
                    drawdown_from_position_peak: None,
                },
            ),
        ]
        .into(),
    };

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.code.as_ref(), Some(&sellable));
    assert_eq!(decision.action, PositionAction::Exit);
    assert!(decision.executable_delta_shares < 0);
}

#[test]
fn held_stock_is_observed_before_an_unheld_discovery_candidate() {
    let held = StockId(1);
    let other = StockId(0);
    let scenario = BehaviorScenario::from_paths(
        [
            (other, path(Some(0.04), Some(0.0))),
            (held, path(Some(0.0), Some(0.0))),
        ],
        0.2,
    );
    let (own, risk) = own_and_risk(&held, 1_000, 1_000, 0.0, 0.10);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Dormant,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.code.as_ref(), Some(&held));
    assert_eq!(decision.action, PositionAction::Hold);
}

#[test]
fn market_discovery_can_select_an_unheld_stock_after_the_sixty_percent_boundary() {
    let held = StockId(0);
    let discovered = StockId(1);
    let scenario = BehaviorScenario::from_paths(
        [
            (held, path(Some(0.0), Some(0.0))),
            (discovered, path(Some(0.0), Some(0.0))),
        ],
        0.2,
    );
    let (own, risk) = own_and_risk(&held, 1_000, 1_000, 0.0, 0.10);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Dormant,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.60,
            index: 1,
        },
    );

    assert_eq!(decision.code.as_ref(), Some(&discovered));
}

#[test]
fn styles_can_interpret_the_same_slow_fall_in_opposite_ways() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(-0.04), Some(0.06)))], 0.3);
    let (own, risk) = no_position();

    let dip_buyer = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
    let momentum = decide_retail_position(
        &strategy(),
        RetailStyle::Momentum,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(dip_buyer.action, PositionAction::TryBuy);
    assert_eq!(dip_buyer.reason, DecisionReason::Pullback);
    assert!(dip_buyer.target_position_fraction > 0.0);
    assert!(dip_buyer.desired_delta_shares > 0);
    assert_eq!(
        dip_buyer.desired_delta_shares,
        dip_buyer.executable_delta_shares
    );
    assert_eq!(momentum.action, PositionAction::Watch);
    assert_eq!(momentum.reason, DecisionReason::NoSignal);
}

#[test]
fn flat_price_never_claims_a_pullback_or_momentum_signal() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, risk) = no_position();

    for style in [RetailStyle::DipBuyer, RetailStyle::Momentum] {
        let decision = decide_retail_position(
            &strategy(),
            style,
            scenario.market(),
            &own,
            scenario.observations(),
            &risk,
            &mut FixedRng {
                value: 0.0,
                index: 0,
            },
        );
        assert_eq!(decision.reason, DecisionReason::NoSignal);
    }
}

#[test]
fn broad_market_decline_changes_a_heavy_holders_response() {
    let code = StockId(0);
    let calm_scenario = BehaviorScenario::from_paths([(code, path(Some(-0.01), Some(0.0)))], 0.3);
    let stress_scenario = BehaviorScenario::from_paths([(code, path(Some(-0.01), Some(0.0)))], 0.8);
    let (own, risk) = own_and_risk(&code, 5_000, 5_000, -0.03, 0.60);

    let calm = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        calm_scenario.market(),
        &own,
        calm_scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
    let stressed = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        stress_scenario.market(),
        &own,
        stress_scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(calm.action, PositionAction::Hold);
    assert_eq!(stressed.action, PositionAction::Reduce);
    assert_eq!(stressed.reason, DecisionReason::BroadMarketRisk);
    assert!(stressed.desired_delta_shares < 0);
}

#[test]
fn same_loss_creates_more_pressure_for_a_heavy_position() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(-0.01), Some(0.0)))], 0.8);
    let (light_own, light_risk) = own_and_risk(&code, 1_000, 1_000, -0.03, 0.10);
    let (heavy_own, heavy_risk) = own_and_risk(&code, 5_000, 5_000, -0.03, 0.60);

    let light = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &light_own,
        scenario.observations(),
        &light_risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
    let heavy = decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &heavy_own,
        scenario.observations(),
        &heavy_risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(light.action, PositionAction::Hold);
    assert_eq!(heavy.action, PositionAction::Reduce);
    assert_eq!(heavy.reason, DecisionReason::BroadMarketRisk);
}

#[test]
fn same_market_price_is_interpreted_from_each_persons_cost_basis() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.3);
    let (losing_own, losing_risk) = own_and_risk(&code, 1_000, 1_000, -0.10, 0.10);
    let (winning_own, winning_risk) = own_and_risk(&code, 1_000, 1_000, 0.10, 0.10);

    let losing = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &losing_own,
        scenario.observations(),
        &losing_risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
    let winning = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &winning_own,
        scenario.observations(),
        &winning_risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(losing.action, PositionAction::Add);
    assert_eq!(losing.reason, DecisionReason::PositionRisk);
    assert_eq!(winning.action, PositionAction::Reduce);
    assert_eq!(winning.reason, DecisionReason::TakeProfit);
}

#[test]
fn dip_buying_and_dormancy_are_tendencies_not_permanent_prohibitions() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.3);
    let (losing_own, losing_risk) = own_and_risk(&code, 1_000, 1_000, -0.10, 0.10);
    let dip_exit = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &losing_own,
        scenario.observations(),
        &losing_risk,
        &mut FixedRng {
            value: 0.99,
            index: 0,
        },
    );
    assert_eq!(dip_exit.action, PositionAction::Reduce);

    let (winning_own, winning_risk) = own_and_risk(&code, 1_000, 1_000, 0.10, 0.10);
    let dormant_profit = decide_retail_position(
        &strategy(),
        RetailStyle::Dormant,
        scenario.market(),
        &winning_own,
        scenario.observations(),
        &winning_risk,
        &mut FixedRng {
            value: 0.99,
            index: 0,
        },
    );
    assert_eq!(dormant_profit.action, PositionAction::Reduce);
    assert_eq!(dormant_profit.reason, DecisionReason::TakeProfit);
}

#[test]
fn adding_to_an_existing_odd_lot_preserves_the_remainder_and_buys_whole_lots() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(-0.04), Some(0.0)))], 0.2);
    let (own, risk) = own_and_risk(&code, 50, 50, 0.0, 0.005);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Add);
    assert!(decision.desired_delta_shares > 0);
    assert_eq!(decision.desired_delta_shares % 100, 0);
    assert_eq!(
        decision.desired_delta_shares,
        decision.executable_delta_shares
    );
}

#[test]
fn reducing_an_odd_lot_position_sells_whole_lots_without_turning_into_exit() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, risk) = own_and_risk(&code, 150, 150, 0.10, 0.015);

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Reduce);
    assert_eq!(decision.desired_delta_shares, -100);
    assert_eq!(decision.executable_delta_shares, -100);
    assert!((decision.target_position_fraction - 0.005).abs() < f64::EPSILON);
}

#[test]
#[should_panic(expected = "missing its equity weight")]
fn malformed_held_position_risk_never_silently_becomes_zero_weight() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, mut risk) = own_and_risk(&code, 100, 100, -0.10, 0.01);
    risk.positions.get_mut(&code).unwrap().equity_weight = None;

    decide_retail_position(
        &strategy(),
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
}

#[test]
fn unavailable_cost_return_is_skipped_without_fabricating_position_risk() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, mut risk) = own_and_risk(&code, 100, 100, 0.0, 0.01);
    risk.positions.get_mut(&code).unwrap().unrealized_return = None;
    let mut no_arrival = strategy();
    no_arrival.arrival_rate = 0.0;

    let decision = decide_retail_position(
        &no_arrival,
        RetailStyle::Panic,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Hold);
    assert_eq!(decision.reason, DecisionReason::NoSignal);
}

#[test]
fn repeated_filled_buy_failures_reduce_willingness_to_try_the_same_pullback() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(-0.04), Some(0.02)))], 0.2);
    let (own, risk) = no_position();
    let mut experienced = RetailExperienceState::new(Money::from_cents(10_000_000)).unwrap();
    experienced.consecutive_failed_buys = 3;
    experienced
        .record_fill(
            &code,
            engine::Side::Buy,
            Money::from_cents(1_100),
            0,
            100,
            None,
            1,
        )
        .unwrap();
    experienced
        .record_fill(
            &code,
            engine::Side::Sell,
            Money::from_cents(1_000),
            100,
            0,
            Some(Money::from_cents(1_100)),
            2,
        )
        .unwrap();
    experienced.consecutive_failed_buys = 3;

    let fresh = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.9,
            index: 0,
        },
    );
    let cautious = decide_retail_position_with_experience(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &experienced,
        200,
        &mut FixedRng {
            value: 0.9,
            index: 0,
        },
    );

    assert_eq!(fresh.action, PositionAction::TryBuy);
    assert_eq!(cautious.action, PositionAction::Watch);
    assert_eq!(cautious.reason, DecisionReason::LowConfidence);
}

#[test]
fn post_exit_cooldown_blocks_reentry_but_not_later_discovery() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(-0.04), Some(0.02)))], 0.2);
    let (own, risk) = no_position();
    let mut experience = RetailExperienceState::new(Money::from_cents(10_000_000)).unwrap();
    experience
        .record_fill(
            &code,
            engine::Side::Buy,
            Money::from_cents(1_100),
            0,
            100,
            None,
            1,
        )
        .unwrap();
    experience
        .record_fill(
            &code,
            engine::Side::Sell,
            Money::from_cents(1_000),
            100,
            0,
            Some(Money::from_cents(1_100)),
            2,
        )
        .unwrap();

    let cooling = decide_retail_position_with_experience(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &experience,
        100,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
    let recovered = decide_retail_position_with_experience(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &experience,
        122,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(cooling.action, PositionAction::Watch);
    assert_eq!(cooling.reason, DecisionReason::PostExitCooldown);
    assert_eq!(recovered.action, PositionAction::TryBuy);
}

#[test]
fn a_previously_hurt_long_term_holder_can_reduce_near_break_even() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(-0.05)))], 0.2);
    let (own, risk) = own_and_risk(&code, 1_000, 1_000, 0.005, 0.10);
    let mut experience = RetailExperienceState::new(Money::from_cents(10_000_000)).unwrap();
    experience.consecutive_failed_buys = 2;

    let decision = decide_retail_position_with_experience(
        &strategy(),
        RetailStyle::LongTerm,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &experience,
        200,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Reduce);
    assert_eq!(decision.reason, DecisionReason::BreakEvenRelief);
}

#[test]
fn observed_profit_giveback_differs_from_a_fresh_position_at_the_same_cost_return() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, mut risk) = own_and_risk(&code, 1_000, 1_000, 0.03, 0.10);
    risk.positions
        .get_mut(&code)
        .unwrap()
        .drawdown_from_position_peak = Some(-0.08);
    let experience = RetailExperienceState::new(Money::from_cents(10_000_000)).unwrap();

    let decision = decide_retail_position_with_experience(
        &strategy(),
        RetailStyle::LongTerm,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &experience,
        200,
        &mut FixedRng {
            value: 0.99,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::Reduce);
    assert_eq!(decision.reason, DecisionReason::ProfitGiveback);
}

#[test]
#[should_panic(expected = "positive finite dip threshold")]
fn decision_rejects_a_non_finite_dip_threshold() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, risk) = no_position();
    let mut invalid = strategy();
    invalid.dip_threshold = f64::NAN;

    decide_retail_position(
        &invalid,
        RetailStyle::Noise,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
}

#[test]
#[should_panic(expected = "non-negative finite volume confirmation")]
fn decision_rejects_a_negative_volume_confirmation() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.2);
    let (own, risk) = no_position();
    let mut invalid = strategy();
    invalid.volume_confirmation = -0.1;

    decide_retail_position(
        &invalid,
        RetailStyle::Noise,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );
}

#[test]
fn thirty_market_minutes_drive_the_signal_instead_of_flat_tick_history() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(-0.03), Some(0.02)))], 0.2);
    let (own, risk) = no_position();

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.action, PositionAction::TryBuy);
    assert_eq!(decision.reason, DecisionReason::Pullback);
}

#[test]
fn unavailable_market_time_history_never_fabricates_a_trend_reason() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(None, None))], 0.0);
    let (own, risk) = no_position();

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::DipBuyer,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.code.as_ref(), Some(&code));
    assert_eq!(decision.reason, DecisionReason::InsufficientHistory);
}

#[test]
fn base_trading_can_supply_liquidity_without_fabricating_a_trend_signal() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(None, None))], 0.0);
    let (own, risk) = no_position();

    let decision = decide_retail_position(
        &strategy(),
        RetailStyle::Noise,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
    );

    assert_eq!(decision.code.as_ref(), Some(&code));
    assert_eq!(decision.action, PositionAction::TryBuy);
    assert_eq!(decision.reason, DecisionReason::InsufficientHistory);
    assert!(decision.desired_delta_shares > 0);
}

#[test]
fn target_position_is_split_into_a_legal_child_sell_order() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(-0.10)))], 0.3);
    let (own, risk) = own_and_risk(&code, 1_000, 1_000, -0.10, 0.10);
    let mut strategy = ZiNoiseStrategy::new(1.0, 500, 0.5).unwrap();

    let intents = strategy
        .decide_with_behavior(
            scenario.market(),
            &own,
            Some(scenario.observations()),
            Some(&risk),
            &mut FixedRng {
                value: 0.0,
                index: 0,
            },
            &engine::GameConfig::proposed_defaults(),
        )
        .intents;

    assert!(matches!(
        intents.as_slice(),
        [engine::Intent::PlaceLimit {
            code: intent_code,
            side: engine::Side::Sell,
            price,
            qty: 500,
        }] if intent_code == &code && *price == engine::LimitPrice::Fixed(Money::from_cents(999))
    ));
}

#[test]
fn target_position_does_not_bypass_t1_when_forming_the_child_order() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(-0.10)))], 0.8);
    let (own, risk) = own_and_risk(&code, 1_000, 0, -0.10, 0.60);
    let mut strategy = ZiNoiseStrategy::new(1.0, 500, 0.5).unwrap();

    assert!(strategy
        .decide_with_behavior(
            scenario.market(),
            &own,
            Some(scenario.observations()),
            Some(&risk),
            &mut FixedRng {
                value: 0.0,
                index: 0
            },
            &engine::GameConfig::proposed_defaults()
        )
        .intents
        .is_empty());
}

#[test]
fn behavior_noise_buy_crosses_a_nearby_ask_without_bidding_the_daily_limit() {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(None, None))], 0.0);
    let (own, risk) = no_position();
    let mut strategy = ZiNoiseStrategy::new(1.0, 500, 0.0).unwrap();
    let decision = strategy.decide_with_behavior(
        scenario.market(),
        &own,
        Some(scenario.observations()),
        Some(&risk),
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
        &engine::GameConfig::proposed_defaults(),
    );
    assert!(matches!(
        decision.intents.as_slice(),
        [engine::Intent::PlaceLimit { code: actual_code, side: engine::Side::Buy, price, qty: 500 }]
            if actual_code == &code && *price == engine::LimitPrice::Fixed(Money::from_cents(1001))
    ));
}

#[test]
fn retailers_with_no_chase_do_not_ratchet_their_bid_after_each_trade() {
    let code = StockId(0);
    let mut scenario = BehaviorScenario::from_paths([(code, path(None, None))], 0.0);
    let stock = scenario.market.stocks.get_mut(&code).unwrap();
    stock.recent_market_minute_prices = vec![Money::from_cents(990)];
    let (own, risk) = no_position();
    let mut strategy = ZiNoiseStrategy::new(1.0, 500, 0.0).unwrap();
    let decision = strategy.decide_with_behavior(
        scenario.market(),
        &own,
        Some(scenario.observations()),
        Some(&risk),
        &mut FixedRng {
            value: 0.0,
            index: 0,
        },
        &engine::GameConfig::proposed_defaults(),
    );
    assert!(matches!(
        decision.intents.as_slice(),
        [engine::Intent::PlaceLimit { code: actual_code, side: engine::Side::Buy, price, qty: 500 }]
            if actual_code == &code && *price == engine::LimitPrice::Fixed(Money::from_cents(991))
    ));
}

#[test]
fn continuous_rally_increases_selling_supply_monotonically_for_holders() {
    use engine::SplitMix64;

    let code = StockId(0);
    let (own, risk) = own_and_risk(&code, 4_000, 4_000, 0.01, 0.40);
    let mut strat = strategy();
    strat.arrival_rate = 1.0;

    let sell_count_for = |thirty_min_return: f64| -> usize {
        let scenario =
            BehaviorScenario::from_paths([(code, path(Some(thirty_min_return), Some(0.0)))], 0.2);
        let mut sells = 0usize;
        for seed in 1_u64..=400 {
            let mut rng = SplitMix64::new(seed);
            let decision = decide_retail_position(
                &strat,
                RetailStyle::Noise,
                scenario.market(),
                &own,
                scenario.observations(),
                &risk,
                &mut rng,
            );
            if matches!(
                decision.action,
                PositionAction::Reduce | PositionAction::Exit
            ) {
                sells += 1;
            }
        }
        sells
    };

    let flat_sells = sell_count_for(0.0);
    let mild_rally_sells = sell_count_for(0.015);
    let strong_rally_sells = sell_count_for(0.045);

    assert!(
        mild_rally_sells > flat_sells,
        "温和拉升(+1.5%)应比横盘激发更多动态卖盘：flat={flat_sells}, mild={mild_rally_sells}"
    );
    assert!(
        strong_rally_sells > mild_rally_sells,
        "强势拉升(+4.5%)应比温和拉升激发更多动态卖盘：mild={mild_rally_sells}, strong={strong_rally_sells}"
    );
}

#[test]
fn continuous_drawdown_increases_dip_buying_even_under_broad_stress() {
    use engine::SplitMix64;

    let code = StockId(0);
    let (own, risk) = no_position();
    let mut strat = strategy();
    strat.arrival_rate = 1.0;

    let buy_count_for = |thirty_min_return: f64, five_day_return: f64| -> usize {
        // decline_fraction = 0.80 => broad_stress = true
        let scenario = BehaviorScenario::from_paths(
            [(code, path(Some(thirty_min_return), Some(five_day_return)))],
            0.80,
        );
        let mut buys = 0usize;
        for seed in 1_u64..=400 {
            let mut rng = SplitMix64::new(seed);
            let decision = decide_retail_position(
                &strat,
                RetailStyle::DipBuyer,
                scenario.market(),
                &own,
                scenario.observations(),
                &risk,
                &mut rng,
            );
            if matches!(
                decision.action,
                PositionAction::TryBuy | PositionAction::Add
            ) {
                buys += 1;
            }
        }
        buys
    };

    let shallow_buys = buy_count_for(-0.01, -0.02);
    let deep_buys = buy_count_for(-0.04, -0.22);

    assert!(
        deep_buys > shallow_buys + 30,
        "即使大盘普跌，阶段深度回撤(-22%)仍应激发显著更高的抄底承接买盘：shallow={shallow_buys}, deep={deep_buys}"
    );
}

/// 观察价每股 1000 分。账户合计净值 1000 万分，现金来自真实余额。
fn cash_demand_decision(
    qty: u32,
    sellable: u32,
    step_bp: u32,
    draw: f64,
    pnl: f64,
) -> engine::PositionDecision {
    let code = StockId(0);
    let scenario = BehaviorScenario::from_paths([(code, path(Some(0.0), Some(0.0)))], 0.0);
    let (mut own, risk) = own_and_risk(&code, qty, sellable, pnl, f64::from(qty) / 10_000.0);
    own.cash = Money::from_cents(risk.equity.cents() - i64::from(qty) * 1_000);
    let mut policy = strategy();
    policy.position_step_bp = step_bp;
    decide_retail_position_with_experience(
        &policy,
        RetailStyle::Noise,
        scenario.market(),
        &own,
        scenario.observations(),
        &risk,
        &RetailExperienceState::new(risk.equity).unwrap(),
        300,
        &mut FixedRng {
            value: draw,
            index: 0,
        },
    )
}

#[test]
fn cash_demand_uses_the_personal_shortfall_and_respects_locked_inventory() {
    // 一次调仓需要 100 万分，现金 45 万分，缺口按整手向下取到 500 股。
    let decision = cash_demand_decision(9_550, 200, 1_000, 0.01, 0.0);
    assert_eq!(decision.action, PositionAction::Reduce);
    assert_eq!(decision.reason, DecisionReason::LiquidityNeed);
    assert_eq!(decision.desired_delta_shares, -500);
    assert_eq!(decision.executable_delta_shares, -200);
    assert_eq!(decision.target_position_fraction, 0.905);
    let locked = cash_demand_decision(9_550, 0, 1_000, 0.01, 0.0);
    assert_eq!(locked.reason, DecisionReason::T1Locked);
    assert_eq!(locked.desired_delta_shares, -500);
    assert_eq!(locked.executable_delta_shares, 0);
}

#[test]
fn cash_demand_is_optional_and_does_not_preempt_risk() {
    let cash_rich = cash_demand_decision(8_000, 8_000, 1_000, 0.01, 0.0);
    assert_ne!(cash_rich.action, PositionAction::Reduce);
    // 相同持仓，偏好更小步幅或本轮不打算备款时仍允许继续买入。
    let smaller = cash_demand_decision(9_550, 9_550, 400, 0.01, 0.0);
    let patient = cash_demand_decision(9_550, 9_550, 1_000, 0.2, 0.0);
    assert_eq!(smaller.action, PositionAction::Add);
    assert_eq!(patient.action, PositionAction::Add);
    let stop = cash_demand_decision(9_550, 9_550, 1_000, 0.01, -0.20);
    assert_eq!(stop.reason, DecisionReason::PositionRisk);
}

#[test]
fn cash_demand_shares_the_normal_arrival_draw_without_an_extra_trade_chance() {
    struct ArrivalRng(u32);
    impl Rng for ArrivalRng {
        fn next_f64(&mut self) -> f64 {
            self.0 += 1;
            match self.0 {
                1 => 0.0, // 先观察持仓。
                2 => 0.9, // 本轮没有非风险调仓需求。
                _ => panic!("本次观察不应再抽取交易机会"),
            }
        }
        fn next_range_u32(&mut self, lo: u32, _: u32) -> u32 {
            lo
        }
    }
    let code = StockId(0);
    for span in [Some(0.0), None] {
        let scenario = BehaviorScenario::from_paths([(code, path(span, None))], 0.0);
        let (mut own, risk) = own_and_risk(&code, 10_000, 10_000, 0.0, 1.0);
        own.cash = Money::ZERO;
        let mut policy = strategy();
        policy.arrival_rate = 0.5;
        let mut rng = ArrivalRng(0);
        let decision = decide_retail_position(
            &policy,
            RetailStyle::Noise,
            scenario.market(),
            &own,
            scenario.observations(),
            &risk,
            &mut rng,
        );
        assert_eq!(decision.action, PositionAction::Hold);
        assert_eq!(rng.0, 2);
    }
}

#[test]
fn cash_demand_prefers_sellable_holdings_and_does_not_round_up_a_small_gap() {
    let locked = StockId(0);
    let available = StockId(1);
    let scenario = BehaviorScenario::from_paths(
        [locked, available].map(|code| (code, path(Some(0.0), None))),
        0.0,
    );
    let (mut own, mut risk) = own_and_risk(&locked, 9_500, 0, 0.0, 0.95);
    let (other, other_risk) = own_and_risk(&available, 500, 500, 0.0, 0.05);
    own.positions.extend(other.positions);
    risk.positions.extend(other_risk.positions);
    own.cash = Money::ZERO;
    let decide = |step_bp| {
        let mut policy = strategy();
        policy.position_step_bp = step_bp;
        decide_retail_position(
            &policy,
            RetailStyle::Noise,
            scenario.market(),
            &own,
            scenario.observations(),
            &risk,
            &mut FixedRng {
                value: 0.0,
                index: 0,
            },
        )
    };
    let sale = decide(1_000);
    assert_eq!(sale.code, Some(available));
    assert_eq!(sale.action, PositionAction::Exit);
    assert_eq!(sale.reason, DecisionReason::LiquidityNeed);
    assert_eq!(sale.executable_delta_shares, -500);
    assert_ne!(decide(99).reason, DecisionReason::LiquidityNeed);
    assert_eq!(decide(100).executable_delta_shares, -100);
}
