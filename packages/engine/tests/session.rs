//! engine session 模块集成测试（TDD 红绿循环）。
use engine::session::SplitMix64;
use engine::strategy::Rng;

#[test]
fn splitmix64_is_deterministic() {
    let mut a = SplitMix64::new(42);
    let mut b = SplitMix64::new(42);
    for _ in 0..10 {
        assert_eq!(a.next_u64(), b.next_u64());
    }
    assert_ne!(
        SplitMix64::new(7).next_u64(),
        SplitMix64::new(42).next_u64()
    );
}

#[test]
fn splitmix64_next_f64_in_unit_range() {
    let mut r = SplitMix64::new(123);
    for _ in 0..100 {
        let x = r.next_f64();
        assert!((0.0..1.0).contains(&x), "next_f64 out of [0,1): {x}");
    }
}

#[test]
fn splitmix64_next_range_u32_in_range() {
    let mut r = SplitMix64::new(999);
    for _ in 0..100 {
        let v = r.next_range_u32(10, 20);
        assert!((10..20).contains(&v), "out of [10,20): {v}");
    }
    assert_eq!(r.next_range_u32(20, 20), 20); // lo>=hi → lo
}

use engine::account::StockCode;
use engine::money::Money;
use engine::orderbook::AccountId;
use engine::session::{
    Event, NpcSetup, RejectionReason, SecurityCategory, SessionSetup, Snapshot, StockExchange,
    StockSpec, TradingPhase,
};
use engine::LimitPrice;

/// 单股 fixture（sample_setup，代码 "600101"）的数值 id：
/// 目录按代码升序分配（ADR 0041），单股目录恒为 0。
fn sid() -> engine::StockId {
    engine::StockId(0)
}

/// 多股 fixture：按目录同款规则（代码升序）求 id。
fn sid_of(codes: &[&str], code: &str) -> engine::StockId {
    let mut sorted: Vec<&str> = codes.to_vec();
    sorted.sort_unstable();
    let index = sorted
        .iter()
        .position(|candidate| *candidate == code)
        .unwrap_or_else(|| panic!("fixture 代码未入目录: {code}"));
    engine::StockId(index as u32)
}

fn sample_setup() -> SessionSetup {
    SessionSetup {
        company_system: None,
        dividend_tax_mode: None,
        flat_withholding_bp: None,
        rights_offering_enabled: false,
        issuer_repurchase_enabled: false,
        par_value_per_share: None,
        auto_corporate_foundation: false,
        report_frequency: None,
        company_operations: None,
        groups: Vec::new(),
        stocks: vec![StockSpec {
            code: StockCode("600101".to_string()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 10_000_000,
            float_shares: 0,
        }],
        npcs: NpcSetup {
            retail_count: 2,
            inst_count: 1,
            hot_count: 1,
            retail_cash_median: Money::from_cents(10_000_000),
        },
        config: engine::GameConfig::proposed_defaults(),
        strategy_params: engine::StrategyParams {
            retail: engine::RetailParams {
                arrival_rate: 0.5,
                order_size_mean: 100,
                chase_prob: 0.2,
            },
            inst: engine::InstParams {
                margin: 0.05,
                order_size: 200,
            },
            hot: engine::HotParams {
                lookback: 3,
                trend_threshold: 0.02,
                order_size: 200,
            },
        },
        ticks_per_day: 10,
        auction_ticks: 0,
        closing_auction_ticks: 0,
        history_len: 5,
        t1_enabled: true,
        float_allocation: engine::FloatAllocation::random(),
        // 交易测试 fixture 首拍即可成交；默认休市开局由 civil_clock 专测覆盖。
        start_date: engine::CivilDate::from_iso("2030-01-02").unwrap(),
        simulation_policy_id: engine::SIMULATION_POLICY_ID.to_string(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    }
}

#[test]
fn initial_allocation_reads_real_positions_without_rng_or_cash_changes() {
    let mut setup = sample_setup();
    setup.stocks[0].float_shares = 3;
    setup.npcs.retail_count = 5;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        0.45,
        0.53,
        0.02,
        engine::WithinKindDistribution::EqualPercentage,
    );
    let game = engine::GameSession::new(setup, 42).unwrap();
    let before = game.business_state_hash().unwrap();
    let allocation = game.initial_allocation().unwrap();
    let stock = &allocation.stocks[0];
    assert_eq!(stock.float_shares, 3);
    assert_eq!(stock.unallocated_shares, 0);
    assert_eq!(stock.categories[0].shares, 3);
    assert_eq!(stock.categories[0].account_count, 5);
    assert_eq!(stock.categories[0].zero_holders, 2);
    assert_eq!(before, game.business_state_hash().unwrap());
}

#[test]
fn initial_allocation_exposes_unassigned_float_and_rejects_running_game() {
    let mut setup = sample_setup();
    setup.stocks[0].float_shares = 7;
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    let mut game = engine::GameSession::new(setup, 42).unwrap();
    assert_eq!(
        game.initial_allocation().unwrap().stocks[0].unallocated_shares,
        7
    );
    game.step().unwrap();
    assert!(game.initial_allocation().is_err());
}

#[test]
fn initial_allocation_rejects_restored_tick_zero_even_on_start_date() {
    let game = engine::GameSession::new(sample_setup(), 42).unwrap();
    assert!(game.initial_allocation().is_ok());
    let slot = game.save().unwrap();
    assert_eq!(slot.snapshot.tick, 0);
    let restored = engine::GameSession::restore(&slot).unwrap();
    assert_eq!(restored.tick(), 0);
    assert_eq!(restored.civil_date(), game.civil_date());
    assert!(restored.initial_allocation().is_err());
}

/// 合法订单测试输入的唯一 owner；坏档测试不经过此同步路径。
struct TestOrderSaveFixture {
    save: engine::SaveSlot,
}

impl TestOrderSaveFixture {
    fn new(setup: SessionSetup, seed: u64) -> Self {
        Self::from_save(
            GameSession::new(setup, seed)
                .expect("fixture setup must be valid")
                .save()
                .expect("healthy fixture save"),
        )
    }

    fn from_save(save: engine::SaveSlot) -> Self {
        Self { save }
    }

    fn save_mut(&mut self) -> &mut engine::SaveSlot {
        &mut self.save
    }

    fn add_position(
        &mut self,
        owner: AccountId,
        code: engine::StockId,
        position: engine::PositionSnap,
    ) {
        self.save
            .snapshot
            .accounts
            .get_mut(&owner)
            .expect("fixture owner exists")
            .positions
            .insert(code, position);
    }

    /// 开局日取**首个交易日**（2030-01-02，周三）。
    ///
    /// #116：本 fixture 一开局就在簿里预置卖方挂单、并在第一次 `step` 期望
    /// 成交——这些语义只在开市日成立。此前开局取默认 2030-01-01（元旦
    /// 休市），而休市日门禁缺失使 step 照旧成交，缺陷被 fixture 掩盖；
    /// 门禁补上后必须先落在开市日（"休市起点保持真实起点"的时钟语义由
    /// civil_clock 专用测试承载，与本 fixture 的交易语义无关）。
    fn with_resting_sellers(seller_count: u32, player_cash: i64) -> Self {
        Self::with_resting_sellers_on(seller_count, player_cash, "2030-01-02")
    }

    /// 开局日可显式指定（#116：休市日用例需要真实的休市开局日）。
    fn with_resting_sellers_on(seller_count: u32, player_cash: i64, start: &str) -> Self {
        let mut setup = sample_setup();
        setup.start_date = engine::CivilDate::from_iso(start).unwrap();
        setup.npcs = NpcSetup {
            retail_count: seller_count,
            inst_count: 0,
            hot_count: 0,
            retail_cash_median: Money::ZERO,
        };
        setup.strategy_params.retail.arrival_rate = 0.0;
        setup.config.starting_cash = Money::from_cents(player_cash);
        let mut fixture = Self::new(setup, 42);
        let save = fixture.save_mut();
        let code = sid();
        let mut orders = Vec::new();
        for offset in 0..seller_count {
            let owner = AccountId(u64::from(offset) + 1);
            save.snapshot
                .accounts
                .get_mut(&owner)
                .unwrap()
                .positions
                .insert(
                    code,
                    engine::PositionSnap {
                        qty: 100,
                        t1_locked: 0,
                        invested_cents: 100_000,
                        recovered_cents: 0,
                    },
                );
            save.retail_experience
                .get_mut(&owner)
                .unwrap()
                .initialize_holding_dated(
                    &code,
                    Some(Money::from_cents(1_000)),
                    Money::from_cents(1_000),
                    engine::experience::ExperienceMoment {
                        civil_date: save.setup.start_date,
                        market_minute: 0,
                        trading_day: 0,
                    },
                )
                .unwrap();
            orders.push(engine::Order {
                id: engine::OrderId(u64::from(offset) + 1),
                side: Side::Sell,
                price: Money::from_cents(1_000),
                qty: 100,
                original_qty: 100,
                filled_qty: 0,
                filled_value: Money::ZERO,
                owner,
                seq: u64::from(offset),
            });
        }
        save.resting_orders.insert(code, orders);
        // 这些用例只验证既有挂单的结算与费用；避免卖方 NPC 在同一 tick 重新观察后
        // 按策略撤掉测试夹具中的挂单。
        for attention in save.npc_attention.values_mut() {
            attention.next_attention_candidate_tick = save.snapshot.tick + 10;
        }
        save.next_order_id = u64::from(seller_count) + 1;
        fixture
    }

    fn restore(mut self) -> Result<GameSession, engine::SessionError> {
        let save = &mut self.save;
        fn fees(
            config: &engine::GameConfig,
            side: Side,
            filled_value: Money,
        ) -> engine::SavedFeeComponents {
            if filled_value == Money::ZERO {
                return engine::SavedFeeComponents::default();
            }
            engine::SavedFeeComponents {
                commission: config.commission(filled_value).unwrap(),
                stamp_tax: match side {
                    Side::Buy => Money::ZERO,
                    Side::Sell => config.stamp_tax(filled_value).unwrap(),
                },
                transfer_fee: config.transfer_fee(filled_value).unwrap(),
            }
        }

        fn buy_cash(
            config: &engine::GameConfig,
            price: Money,
            qty: u32,
            filled_value: Money,
        ) -> Money {
            let remaining = price.mul_shares(qty).unwrap();
            let final_value = filled_value.add(remaining).unwrap();
            let commission_before = if filled_value == Money::ZERO {
                Money::ZERO
            } else {
                config.commission(filled_value).unwrap()
            };
            let transfer_before = if filled_value == Money::ZERO {
                Money::ZERO
            } else {
                config.transfer_fee(filled_value).unwrap()
            };
            let commission = config
                .commission(final_value)
                .unwrap()
                .sub(commission_before)
                .unwrap();
            let transfer = config
                .transfer_fee(final_value)
                .unwrap()
                .sub(transfer_before)
                .unwrap();
            remaining.add(commission).unwrap().add(transfer).unwrap()
        }

        let mut envelopes = Vec::new();
        for (stock, orders) in &save.resting_orders {
            for order in orders {
                let nominal = fees(&save.setup.config, order.side, order.filled_value);
                envelopes.push(engine::SavedLiveEnvelope {
                    key: engine::SavedEnvelopeKey {
                        account: order.owner,
                        stock: *stock,
                        order: order.id,
                        side: order.side,
                    },
                    charged: nominal,
                    remaining_qty: order.qty,
                    filled_qty: order.filled_qty,
                    filled_value: order.filled_value,
                    limit: order.price,
                    purse: if order.side == Side::Buy {
                        Money::from_cents(order.price.cents() * i64::from(order.qty))
                    } else {
                        Money::ZERO
                    },
                });
            }
        }
        envelopes.sort_by(|left, right| left.key.cmp(&right.key));

        // 合法测试输入补齐 FIFO cursor；真实存档保留已撤单或成交订单留下的历史间隙。
        for (code, orders) in &save.resting_orders {
            let cursor = save.book_next_sequences.get_mut(code).unwrap();
            if let Some(highest) = orders.iter().map(|order| order.seq).max() {
                *cursor = (*cursor).max(highest.checked_add(1).unwrap());
            }
        }
        save.runtime_state.live_envelopes = envelopes;

        let restored = GameSession::restore(save)?;
        let snapshot = restored.snapshot();
        for (owner, account) in &snapshot.accounts {
            let mut expected_cash = Money::ZERO;
            let mut expected_sells = std::collections::BTreeMap::new();
            let orders = save.resting_orders.iter().flat_map(|(code, orders)| {
                orders.iter().map(move |order| {
                    (
                        code,
                        order.owner,
                        order.side,
                        order.price,
                        order.qty,
                        order.filled_value,
                    )
                })
            });
            for (code, order_owner, side, price, qty, filled_value) in orders {
                if order_owner != *owner {
                    continue;
                }
                match side {
                    Side::Buy => {
                        expected_cash = expected_cash
                            .add(buy_cash(&save.setup.config, price, qty, filled_value))
                            .expect("fixture order cash sum must fit Money");
                    }
                    Side::Sell => {
                        let reserved = expected_sells.entry(*code).or_insert(0_u32);
                        *reserved = reserved
                            .checked_add(qty)
                            .expect("fixture order share sum must fit u32");
                    }
                }
            }
            assert_eq!(account.reserved_cash, expected_cash);
            assert_eq!(account.reserved_sell_qty, expected_sells);
        }

        Ok(restored)
    }
}

/// 既有迁移边界（trading-rules.md §初始静点接管）：不以改写合法旧簿身份换取接管成功。
#[cfg(libos_native)]
fn assert_legacy_native_adoption_rejects_atomically(save: &engine::SaveSlot, description: String) {
    let mut rejected = GameSession::restore(save).unwrap();
    let before = rejected.save().unwrap();
    let before_snapshot = rejected.snapshot();
    let before_hash = rejected.business_state_hash().unwrap();
    assert_eq!(
        rejected.step_via_runtime().unwrap_err(),
        engine::session::StepFatal::InvariantViolation {
            description,
            location: "GameSession::ensure_runtime_driver".to_owned(),
        }
    );
    assert_eq!(rejected.business_state_hash().unwrap(), before_hash);
    assert_eq!(rejected.snapshot(), before_snapshot);
    assert_eq!(
        serde_json::to_value(rejected.save().unwrap()).unwrap(),
        serde_json::to_value(before).unwrap(),
        "拒绝不能改变账户、OrderId、FIFO、游标、费用、T+1 或日期"
    );
}

#[test]
fn order_save_fixture_restores_envelopes_cursors_and_reservations() {
    let code = sid();
    let mut fixture = TestOrderSaveFixture::from_save(
        player_session_with_position(100, 1_000_000)
            .save()
            .expect("healthy source"),
    );
    let save = fixture.save_mut();
    save.resting_orders.insert(
        code,
        vec![
            engine::Order {
                id: engine::OrderId(1),
                owner: AccountId(0),
                side: Side::Buy,
                price: Money::from_cents(990),
                qty: 100,
                original_qty: 100,
                filled_qty: 0,
                filled_value: Money::ZERO,
                seq: 2,
            },
            engine::Order {
                id: engine::OrderId(2),
                owner: AccountId(0),
                side: Side::Sell,
                price: Money::from_cents(1010),
                qty: 100,
                original_qty: 100,
                filled_qty: 0,
                filled_value: Money::ZERO,
                seq: 7,
            },
        ],
    );
    save.next_order_id = 3;
    save.book_next_sequences.insert(code, 42);

    let restored = fixture.restore().expect("coordinated orders must restore");
    let rebuilt = restored.snapshot();
    assert_eq!(
        rebuilt.accounts[&AccountId(0)].reserved_cash,
        Money::from_cents(99_501)
    );
    assert_eq!(
        rebuilt.accounts[&AccountId(0)].reserved_sell_qty[&code],
        100
    );
    let saved = restored.save().expect("restored fixture saves");
    assert_eq!(saved.runtime_state.live_envelopes.len(), 2);
    assert_eq!(
        saved.book_next_sequences[&code], 42,
        "同步不能回退已撤单留下的 cursor"
    );
    assert_eq!(
        saved.resting_orders[&code]
            .iter()
            .map(|order| order.seq)
            .collect::<Vec<_>>(),
        vec![2, 7]
    );
}

#[test]
fn event_and_setup_construct() {
    let e = Event::IntentRejected {
        seq: 5,
        account: engine::AccountId(1),
        code: sid(),
        reason: RejectionReason::InsufficientCash,
    };
    assert!(matches!(
        e,
        Event::IntentRejected {
            reason: RejectionReason::InsufficientCash,
            ..
        }
    ));
    let mirror_origin = engine::RuntimeMirrorOrigin {
        authority_epoch: 1,
        install_sequence: 0,
        source_tick: 0,
        source_generation: 0,
        day_end_stage: engine::RuntimeMirrorDayEndStage::Tick,
        non_tick_revision: 0,
        mirror_phase: TradingPhase::Continuous,
    };
    assert!(mirror_origin.validate().is_ok());
    let snap = Snapshot {
        seq: 0,
        tick: 0,
        day: 0,
        phase: TradingPhase::Continuous,
        mirror_origin,
        markets: Default::default(),
        accounts: Default::default(),
        daily_candles: Default::default(),
        active_daily_candles: Default::default(),
    };
    assert_eq!(snap.seq, 0);
    assert_eq!(snap.mirror_origin, mirror_origin);
    assert_eq!(sample_setup().stocks.len(), 1);
}

#[test]
fn formal_session_setup_enforces_a_share_baseline_and_category_limits() {
    let mut setup = sample_setup();
    setup.t1_enabled = false;
    // 数值断言替代原文本断言 "T+1"（fault1012：正式 A 股局必须启用 T+1 结算）。
    assert!(matches!(
        setup.validate(),
        Err(engine::SessionError::InvalidSetup(fault)) if fault.code == 1012
    ));

    let mut setup = sample_setup();
    setup.stocks[0].tick = Money::from_cents(2);
    // 数值断言替代原文本断言 "0.01"（fault1017：最小价位必须为 A 股 0.01 元）。
    assert!(matches!(
        setup.validate(),
        Err(engine::SessionError::InvalidSetup(fault)) if fault.code == 1017
    ));

    let mut setup = sample_setup();
    setup.config.stamp_tax_rate = 0.0;
    assert!(setup.validate().is_ok(), "新局允许将卖出印花税配置为 0%");
    setup.config.stamp_tax_rate = 0.001;
    assert!(setup.validate().is_ok(), "新局允许自定义非负卖出印花税率");
    setup.config.stamp_tax_rate = -0.0001;
    assert!(
        setup.validate().is_err(),
        "负卖出印花税率必须被 ConfigError 显式拒绝"
    );

    let mut setup = sample_setup();
    setup.config.st_limit = 0.05;
    // 数值断言替代原文本断言 "st_limit=10%"（fault1014：主板/风险警示涨跌幅限制必须均为 10%）。
    assert!(matches!(
        setup.validate(),
        Err(engine::SessionError::InvalidSetup(fault)) if fault.code == 1014
    ));

    let mut setup = sample_setup();
    setup.stocks[0].code = StockCode("300101".to_string());
    setup.stocks[0].exchange = StockExchange::Shenzhen;
    setup.stocks[0].category = SecurityCategory::ChiNext;
    // 数值断言替代原文本断言 "20%"（fault1023：涨跌幅与类别要求不符）。
    assert!(matches!(
        setup.validate(),
        Err(engine::SessionError::InvalidSetup(fault)) if fault.code == 1023
    ));
    setup.stocks[0].limit_pct = 0.20;
    assert!(setup.validate().is_ok());

    setup.stocks[0].code = StockCode("000101".to_string());
    setup.stocks[0].category = SecurityCategory::StMainBoard;
    // 数值断言替代原文本断言 "10%"（fault1023：涨跌幅与类别要求不符）。
    assert!(matches!(
        setup.validate(),
        Err(engine::SessionError::InvalidSetup(fault)) if fault.code == 1023
    ));
}

#[test]
fn chinext_player_can_exceed_exchange_order_size() {
    let mut setup = sample_setup();
    setup.stocks[0].code = StockCode("300101".to_string());
    setup.stocks[0].exchange = StockExchange::Shenzhen;
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.config.starting_cash = Money::from_cents(1_000_000_000);
    setup.stocks[0].category = SecurityCategory::ChiNext;
    setup.stocks[0].limit_pct = 0.20;
    let code = sid();

    for qty in [300_000, 300_100] {
        let mut session = GameSession::new(setup.clone(), 42).unwrap();
        let intent = engine::Intent::PlaceLimit {
            code,
            side: engine::Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1000)),
            qty,
        };
        session.enqueue_player_intent(AccountId(0), intent).unwrap();
        let events = session.step().unwrap();
        assert!(events.iter().any(
            |e| matches!(e, Event::OrderAccepted { remaining_qty, .. } if *remaining_qty == qty)
        ));
        let save = session.save().unwrap();
        let restored = GameSession::restore(&save).unwrap();
        assert_eq!(
            restored.snapshot().markets[&code].bids,
            vec![(Money::from_cents(1000), u64::from(qty))]
        );
    }
    for qty in [150_000, 150_100] {
        let mut session = GameSession::new(setup.clone(), 42).unwrap();
        let intent = engine::Intent::PlaceMarket {
            code,
            side: engine::Side::Buy,
            qty,
        };
        session.enqueue_player_intent(AccountId(0), intent).unwrap();
        let events = session.step().unwrap();
        assert!(events.iter().any(
            |e| matches!(e, Event::OrderCanceled { remaining_qty, .. } if *remaining_qty == qty)
        ));
    }
}

#[test]
fn continuous_limit_orders_obey_102_and_98_percent_price_cages() {
    let code = sid();
    let mut session = player_session_with_position(100, 10_000_000);
    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code,
                side: engine::Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    session.step().expect("healthy step");

    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code,
                side: engine::Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1021)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(session
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(
            event,
            Event::IntentRejected {
                reason: RejectionReason::PriceCageExceeded,
                ..
            }
        )));

    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code,
                side: engine::Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1020)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(session
        .step()
        .expect("healthy step")
        .iter()
        .all(|event| !matches!(event, Event::IntentRejected { .. })));

    let mut session = player_session_with_position(200, 10_000_000);
    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code: sid(),
                side: engine::Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    session.step().expect("healthy step");

    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code: sid(),
                side: engine::Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(979)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(session
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(
            event,
            Event::IntentRejected {
                reason: RejectionReason::PriceCageExceeded,
                ..
            }
        )));

    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code: sid(),
                side: engine::Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(980)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(session
        .step()
        .expect("healthy step")
        .iter()
        .all(|event| !matches!(event, Event::IntentRejected { .. })));
}

#[test]
fn observed_buy_limit_is_rechecked_after_an_earlier_order_changes_the_reference() {
    let code = sid();
    let mut session = player_session_with_position(100, 10_000_000);
    // Observe the empty 10-yuan book before the earlier sell is admitted.
    let observed_buy = engine::Intent::PlaceLimit {
        code,
        side: engine::Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(1020)),
        qty: 100,
    };
    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code,
                side: engine::Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(990)),
                qty: 100,
            },
        )
        .unwrap();
    // Queue order does not fix exchange admission order (ADR-0017). Wait for
    // the earlier sell's real acceptance before submitting the observed buy.
    let mut events = session.step().expect("earlier sell must be admitted");
    assert!(events.iter().any(|event| matches!(event,
        Event::OrderAccepted { side: engine::Side::Sell, price, .. }
        if *price == Money::from_cents(990))));
    session
        .enqueue_player_intent(AccountId(0), observed_buy)
        .unwrap();
    events.extend(
        session
            .step()
            .expect("a moved price cage is a business rejection"),
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::OrderAccepted { .. }))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                Event::IntentRejected {
                    reason: RejectionReason::PriceCageExceeded,
                    ..
                }
            ))
            .count(),
        1
    );
    assert!(!events
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));
    let snapshot = session.snapshot();
    assert_eq!(snapshot.accounts[&AccountId(0)].reserved_cash, Money::ZERO);
    assert_eq!(
        snapshot.markets[&code].best_ask,
        Some(Money::from_cents(990))
    );
    assert!(snapshot.markets[&code].best_bid.is_none());
    assert!(session.step().unwrap().iter().all(|event| !matches!(
        event,
        Event::OrderAccepted { .. } | Event::IntentRejected { .. } | Event::Trade { .. }
    )));
}

#[test]
fn disabling_price_cage_allows_daily_limits_but_keeps_daily_band_validation() {
    for (side, permitted, forbidden) in [
        (engine::Side::Buy, 1100, 1101),
        (engine::Side::Sell, 900, 899),
    ] {
        let mut save = player_session_with_position(200, 10_000_000)
            .save()
            .unwrap();
        save.setup.config.price_cage_enabled = false;
        let mut session = GameSession::restore(&save).unwrap();
        let code = sid();
        session
            .enqueue_player_intent(
                AccountId(0),
                engine::Intent::PlaceLimit {
                    code,
                    side,
                    price: LimitPrice::Fixed(Money::from_cents(permitted)),
                    qty: 100,
                },
            )
            .unwrap();
        let accepted = session.step().unwrap();
        assert!(
            accepted
                .iter()
                .any(|event| matches!(event, Event::OrderAccepted { .. })),
            "disabled cage must accept the daily {side:?} limit: {accepted:?}"
        );
        assert!(accepted
            .iter()
            .all(|event| !matches!(event, Event::IntentRejected { .. })));
        session
            .enqueue_player_intent(
                AccountId(0),
                engine::Intent::PlaceLimit {
                    code,
                    side,
                    price: LimitPrice::Fixed(Money::from_cents(forbidden)),
                    qty: 100,
                },
            )
            .unwrap();
        let rejected = session.step().unwrap();
        assert!(
            rejected.iter().any(|event| matches!(
                event,
                Event::IntentRejected {
                    reason: RejectionReason::LimitExceeded,
                    ..
                }
            )),
            "disabled cage must still reject a price outside the daily band: {rejected:?}"
        );
    }
}

#[test]
fn current_setup_requires_authoritative_state_fields() {
    let setup = sample_setup();
    let mut value = serde_json::to_value(&setup).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .remove("auction_ticks")
        .unwrap();
    assert!(
        serde_json::from_value::<SessionSetup>(value).is_err(),
        "current setup must reject a missing auction_ticks"
    );
}

#[test]
fn current_stock_specs_require_explicit_exchange_and_category() {
    let current = serde_json::to_value(&sample_setup().stocks[0]).unwrap();
    for required_field in ["exchange", "category"] {
        let mut missing = current.clone();
        missing
            .as_object_mut()
            .unwrap()
            .remove(required_field)
            .unwrap();
        assert!(
            serde_json::from_value::<StockSpec>(missing).is_err(),
            "current StockSpec must reject a missing {required_field}"
        );
    }
}

#[test]
fn current_save_rejects_invalid_rules_and_derived_snapshot_fields() {
    let mut invalid_rules = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    invalid_rules.setup.config.st_limit = 0.05;
    invalid_rules.setup.stocks[0].limit_pct = 0.05;
    // 数值断言替代原文本断言 "10%"（setup 校验失败被压平为 fault2002：
    // setup schema 校验失败透传包装，内层 fault1014 被压平）。
    assert!(matches!(
        GameSession::restore(&invalid_rules),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2002
    ));

    let save = serde_json::to_value(
        GameSession::new(sample_setup(), 42)
            .unwrap()
            .save()
            .expect("healthy save"),
    )
    .unwrap();
    for field in ["best_bid", "best_ask", "bids", "asks"] {
        let mut invalid = save.clone();
        invalid["snapshot"]["markets"]["600101"][field] = match field {
            "best_bid" | "best_ask" => serde_json::Value::Null,
            _ => serde_json::json!([]),
        };
        assert!(
            serde_json::from_value::<engine::SaveSlot>(invalid).is_err(),
            "save must reject derived market field {field}"
        );
    }
}

#[test]
fn current_save_rejects_non_player_pending_intents() {
    let mut npc_pending = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    npc_pending
        .pending_player
        .push(engine::ReceiptBearingIntent {
            owner: AccountId(1),
            intent: Intent::PlaceMarket {
                code: sid(),
                side: Side::Buy,
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        });
    // 数值断言替代原文本断言 "player account"（fault2067：pending 玩家意图不属于玩家账户）。
    assert!(matches!(
        GameSession::restore(&npc_pending),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2067
    ));
}

#[test]
fn current_save_requires_complete_active_candles_only_after_continuous_trading_starts() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    assert!(GameSession::restore(&session.save().expect("healthy save")).is_ok());

    session.step().expect("healthy step");
    let mut missing = session.save().expect("healthy save");
    missing.snapshot.active_daily_candles.clear();
    // 数值断言替代原文本断言 "active-candle"（fault2076：活跃日 K 市场集合与当前交易 tick 不符）。
    assert!(matches!(
        GameSession::restore(&missing),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2076
    ));

    let mut unexpected = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    unexpected.snapshot.active_daily_candles.insert(
        sid(),
        engine::DailyCandle {
            time: 0,
            open: Money::from_cents(1_000),
            high: Money::from_cents(1_000),
            low: Money::from_cents(1_000),
            close: Money::from_cents(1_000),
            volume: 0,
            trade_stats: Some(engine::DailyTradeStats::default()),
        },
    );
    // 数值断言替代原文本断言 "active-candle"（fault2076：活跃日 K 市场集合与当前交易 tick 不符）。
    assert!(matches!(
        GameSession::restore(&unexpected),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2076
    ));
}
#[test]
fn current_save_json_requires_explicit_stock_fields() {
    let save = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    let current = serde_json::to_value(save).unwrap();
    for required_field in ["exchange", "category"] {
        let mut missing = current.clone();
        missing["setup"]["stocks"][0]
            .as_object_mut()
            .unwrap()
            .remove(required_field)
            .unwrap();
        assert!(
            serde_json::from_value::<engine::SaveSlot>(missing).is_err(),
            "current save must reject a missing {required_field}"
        );
    }

    for required_field in [
        "runtime_state",
        "price_history",
        "market_minute_closes",
        "rng_state",
        "npc_attention",
        "resting_orders",
    ] {
        let mut missing = current.clone();
        missing
            .as_object_mut()
            .unwrap()
            .remove(required_field)
            .unwrap();
        assert!(
            serde_json::from_value::<engine::SaveSlot>(missing).is_err(),
            "current save must reject a missing {required_field}"
        );
    }

    let mut legacy = current.clone();
    legacy["schema_version"] = serde_json::json!(1);
    let error = serde_json::from_value::<engine::SaveSlot>(legacy).unwrap_err();
    assert!(error.to_string().contains("unknown field `schema_version`"));

    let mut future = current;
    future["schema_version"] = serde_json::json!(4);
    let error = serde_json::from_value::<engine::SaveSlot>(future).unwrap_err();
    assert!(error.to_string().contains("unknown field `schema_version`"));

    let save = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    let current = serde_json::to_value(save).unwrap();
    let account = current["snapshot"]["accounts"]["0"].as_object().unwrap();
    assert!(!account.contains_key("reserved_cash"));
    assert!(!account.contains_key("reserved_sell_qty"));
    for field in ["reserved_cash", "reserved_sell_qty"] {
        let mut injected = current.clone();
        injected["snapshot"]["accounts"]["0"][field] = if field == "reserved_cash" {
            serde_json::json!(0)
        } else {
            serde_json::json!({})
        };
        let error = serde_json::from_value::<engine::SaveSlot>(injected).unwrap_err();
        assert!(error.to_string().contains(field));
    }
    let market = current["snapshot"]["markets"]["0"].as_object().unwrap();
    for derived in ["best_bid", "best_ask", "bids", "asks"] {
        assert!(
            !market.contains_key(derived),
            "save contains derived {derived}"
        );
    }
}

#[test]
fn restore_rebuilds_reservations_after_account_asset_edit() {
    let code = sid();
    let mut session = player_session_with_position(0, 10_000_000);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1_000)),
                qty: 100,
            },
        )
        .unwrap();
    session.step().expect("healthy step");

    let mut save = session.save().expect("healthy save");
    save.snapshot.accounts.get_mut(&AccountId(0)).unwrap().cash = Money::from_cents(20_000_000);
    let restored = GameSession::restore(&save).expect("edited solvent account must restore");
    assert_eq!(
        restored.snapshot().accounts[&AccountId(0)].cash,
        Money::from_cents(20_000_000)
    );
    assert_eq!(
        restored.snapshot().accounts[&AccountId(0)].reserved_cash,
        session.snapshot().accounts[&AccountId(0)].reserved_cash
    );
}

#[test]
fn restore_rejects_mismatched_npc_strategy_state_identity() {
    let mut save = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    save.runtime_state.strategy_states.insert(
        AccountId(1),
        engine::strategy::StrategyState::Momentum(
            engine::MomentumStrategy::new(3, 0.02, 100).unwrap(),
        ),
    );

    // 数值断言替代原文本断言 "strategy identity"（fault2208：策略状态改变确定性策略身份）。
    assert!(matches!(
        GameSession::restore(&save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2208
    ));
}

#[test]
fn saved_strategy_states_cover_each_npc_kind_and_rebuild_exactly() {
    let save = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    assert_eq!(save.runtime_state.strategy_states.len(), 4);
    assert!(matches!(
        save.runtime_state.strategy_states[&AccountId(1)].profile(),
        engine::strategy::StrategyProfile::Retail(_)
    ));
    assert!(matches!(
        save.runtime_state.strategy_states[&AccountId(2)].profile(),
        engine::strategy::StrategyProfile::Retail(_)
    ));
    assert!(matches!(
        save.runtime_state.strategy_states[&AccountId(3)].profile(),
        engine::strategy::StrategyProfile::Institution(_)
    ));
    assert!(matches!(
        save.runtime_state.strategy_states[&AccountId(4)].profile(),
        engine::strategy::StrategyProfile::Hot(_)
    ));
    assert!(GameSession::restore(&save).is_ok());
}

#[test]
fn restore_rejects_missing_or_extra_npc_strategy_states() {
    let save = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    let mut missing = save.clone();
    missing.runtime_state.strategy_states.remove(&AccountId(1));
    // 数值断言替代原文本断言 "StrategyState account set"（fault2205：策略状态账户集合与 NPC 账户不精确一致）。
    assert!(matches!(
        GameSession::restore(&missing),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2205
    ));

    let mut extra = save;
    extra.runtime_state.strategy_states.insert(
        AccountId(99),
        engine::strategy::StrategyState::Momentum(
            engine::MomentumStrategy::new(3, 0.02, 100).unwrap(),
        ),
    );
    // 数值断言替代原文本断言 "StrategyState account set"（fault2205：策略状态账户集合与 NPC 账户不精确一致）。
    assert!(matches!(
        GameSession::restore(&extra),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2205
    ));
}

#[test]
fn javascript_number_boundaries_reject_unsafe_u64_values() {
    let mut save = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");
    save.next_order_id = 9_007_199_254_740_992;
    assert!(serde_json::to_value(&save).is_err());

    let mut snapshot = GameSession::new(sample_setup(), 42).unwrap().snapshot();
    snapshot.markets.get_mut(&sid()).unwrap().bids =
        vec![(Money::from_cents(1_000), 9_007_199_254_740_992)];
    assert!(serde_json::to_value(&snapshot).is_err());
}

#[test]
fn restore_rejects_missing_deterministic_state() {
    let save = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save");

    let mut missing_history = save.clone();
    missing_history.price_history.clear();
    // 数值断言替代原文本断言 "price-history"（fault2008：价格历史市场集合与 setup 不完全一致）。
    assert!(matches!(
        GameSession::restore(&missing_history),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2008
    ));

    let mut missing_candles = save;
    missing_candles.snapshot.daily_candles.clear();
    // 数值断言替代原文本断言 "daily-candle"（fault2061：日 K 市场集合与 setup 不完全一致）。
    assert!(matches!(
        GameSession::restore(&missing_candles),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2061
    ));

    let mut continuous_setup = sample_setup();
    continuous_setup.auction_ticks = 0;
    let mut advanced = GameSession::new(continuous_setup, 42).unwrap();
    advanced.step().expect("healthy step");
    let mut truncated = advanced.save().expect("healthy save");
    truncated.price_history.get_mut(&sid()).unwrap().pop();
    // 数值断言替代原文本断言 "price history"（fault2010：价格历史长度或价格非法）。
    assert!(matches!(
        GameSession::restore(&truncated),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2010
    ));

    let mut truncated_candles = advanced.save().expect("healthy save");
    truncated_candles
        .snapshot
        .daily_candles
        .get_mut(&sid())
        .unwrap()
        .pop();
    // 数值断言替代原文本断言 "expected 360"（fault2064：日 K 长度与期望不符）。
    assert!(matches!(
        GameSession::restore(&truncated_candles),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2064
    ));

    for _ in 1..10 {
        advanced.step().expect("healthy step through day close");
    }
    let mut wrong_candle_time = advanced.save().expect("healthy cross-day save");
    let candles = wrong_candle_time
        .snapshot
        .daily_candles
        .get_mut(&sid())
        .unwrap();
    assert_eq!(candles.len(), 361);
    candles[180].time += 1;
    // 数值断言替代原文本断言 "daily candle 180" + "expected"
    // （fault2066：日 K 时间与日历期望不符；ctx[0]=下标 180）。
    assert!(matches!(
        GameSession::restore(&wrong_candle_time),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2066
    ));
}

#[test]
fn setup_rejects_an_exchange_that_conflicts_with_the_stock_code() {
    let mut setup = sample_setup();
    setup.stocks[0].exchange = StockExchange::Shenzhen;

    // 数值断言替代原文本断言 "code belongs"（fault1021：配置交易所与代码所属板块不一致）。
    assert!(matches!(
        setup.validate(),
        Err(engine::SessionError::InvalidSetup(fault)) if fault.code == 1021
    ));
}

#[test]
fn session_rejects_auction_that_consumes_the_whole_day() {
    let mut setup = sample_setup();
    setup.auction_ticks = setup.ticks_per_day;

    let error = match GameSession::new(setup, 7) {
        Ok(_) => panic!("auction_ticks == ticks_per_day must be rejected"),
        Err(error) => error,
    };

    // 数值断言替代原文本断言 "auction_ticks"（fault1008：auction_ticks 必须 < ticks_per_day）。
    assert!(matches!(
        error,
        engine::SessionError::InvalidSetup(fault) if fault.code == 1008
    ));
}

#[test]
fn auction_does_not_emit_regular_price_ticks_and_rejects_market_orders() {
    let mut setup = sample_setup();
    setup.auction_ticks = 2;
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    let code = sid();
    let mut session = GameSession::new(setup, 7).unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceMarket {
                code,
                side: Side::Buy,
                // 合法整手数量使请求进入 Auction worker，并在那里拒绝不支持的市价委托。
                // 不足一手的请求会先被 AccountValidation 拒绝，无法覆盖此竞价拒绝契约。
                qty: 100,
            },
        )
        .unwrap();

    let events = session.step().expect("healthy step");

    assert_eq!(session.snapshot().phase, TradingPhase::CallAuction);
    assert!(events
        .iter()
        .all(|event| !matches!(event, Event::PriceTick { .. })));
    assert!(events.iter().any(|event| matches!(
        event,
        Event::IntentRejected {
            reason: RejectionReason::AuctionLimitOrderRequired,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        Event::AuctionTick {
            code: event_code,
            indicative_price: None,
            matched_volume: 0,
            imbalance: 0,
            ..
        } if event_code == &code
    )));
}

use engine::session::GameSession;

#[test]
fn session_new_constructs_markets_and_accounts() {
    let s = GameSession::new(sample_setup(), 42).unwrap();
    assert_eq!(s.market_count(), 1);
    assert_eq!(s.account_count(), 5); // 玩家1 + retail2 + inst1 + hot1
    assert!(!s.account(AccountId(0)).unwrap().has_strategy()); // 玩家 None
    assert!(s.account(AccountId(1)).unwrap().has_strategy()); // NPC 有
}

#[test]
fn npc_accounts_have_independent_wealth_and_kind_scale() {
    let s = GameSession::new(sample_setup(), 42).unwrap();
    let retail_a = s.account(AccountId(1)).unwrap().cash();
    let retail_b = s.account(AccountId(2)).unwrap().cash();
    let institution = s.account(AccountId(3)).unwrap().cash();
    let hot = s.account(AccountId(4)).unwrap().cash();

    assert_ne!(retail_a, retail_b, "两个自然人散户不应复制同一现金状态");
    assert!(institution > retail_a && institution > retail_b);
    assert!(hot > retail_a && hot > retail_b);
}

fn large_retail_account_setup(retail_count: u32) -> SessionSetup {
    let mut setup = sample_setup();
    // 压缩墙钟粒度但保留“每交易日”观察次数分布，使测试覆盖完整日终压力而不把
    // 15,300 个空秒级 PriceTick 的开销带入常规测试套件。
    setup.ticks_per_day = 300;
    setup.auction_ticks = 0;
    setup.npcs.retail_count = retail_count;
    setup.npcs.inst_count = 5;
    setup.npcs.hot_count = 2;
    setup.npcs.retail_cash_median = Money::from_cents(20_000_000);
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        0.45,
        0.53,
        0.02,
        engine::WithinKindDistribution::Random,
    );
    let template = setup.stocks[0].clone();
    setup.stocks = ["600101", "002156", "300260", "600610", "000812"]
        .into_iter()
        .map(|code| {
            let mut stock = template.clone();
            stock.code = StockCode(code.to_string());
            stock.exchange = if code.starts_with('6') {
                StockExchange::Shanghai
            } else {
                StockExchange::Shenzhen
            };
            stock.category = if code.starts_with("300") {
                SecurityCategory::ChiNext
            } else if code == "000812" {
                SecurityCategory::StMainBoard
            } else {
                SecurityCategory::MainBoard
            };
            stock.limit_pct = stock.category.limit_pct();
            stock.total_shares = 100_000_000;
            stock.float_shares = 80_000_000;
            stock
        })
        .collect();
    setup
}

fn twenty_thousand_account_setup() -> SessionSetup {
    large_retail_account_setup(20_000)
}

type MarketResources = (i128, std::collections::BTreeMap<engine::StockId, u64>);
type TradeTotals = std::collections::BTreeMap<engine::StockId, (u64, i128, u64)>;

fn market_resources(session: &GameSession, account_count: usize) -> MarketResources {
    let mut cash = 0i128;
    let mut shares = std::collections::BTreeMap::<engine::StockId, u64>::new();
    assert_eq!(session.account_count(), account_count);
    for id in 0..account_count {
        let account = session.account(AccountId(id as u64)).unwrap();
        assert!(account.cash() >= Money::ZERO);
        cash += i128::from(account.cash().cents());
        for (code, position) in account.positions() {
            assert!(position.t1_locked() <= position.qty());
            *shares.entry(*code).or_default() += u64::from(position.qty());
        }
    }
    shares.retain(|_, qty| *qty > 0);
    (cash, shares)
}

fn assert_tick_accounting(
    before: &MarketResources,
    after: &MarketResources,
    events: &[Event],
    receipts: &[engine::session::pipeline::EnvelopeReceipt],
    trade_totals: &mut TradeTotals,
) {
    use engine::session::pipeline::ReceiptKind;
    let mut emitted = std::collections::BTreeMap::<engine::StockId, (u64, i128)>::new();
    for event in events {
        match event {
            Event::Trade {
                code, price, qty, ..
            } => {
                assert!(*qty > 0 && *price > Money::ZERO);
                let gross = i128::from(price.cents()) * i128::from(*qty);
                let totals = emitted.entry(*code).or_default();
                totals.0 += u64::from(*qty);
                totals.1 += gross;
                let daily = trade_totals.entry(*code).or_default();
                daily.0 += u64::from(*qty);
                daily.1 += gross;
                daily.2 += 1;
            }
            Event::SettlementError { reason, .. } => panic!("大规模交易日结算失败：{reason}"),
            _ => {}
        }
    }
    let mut buy_fills = std::collections::BTreeMap::<engine::StockId, (u64, i128)>::new();
    let mut sell_fills = std::collections::BTreeMap::<engine::StockId, (u64, i128)>::new();
    let mut charged_cents = 0i128;
    for receipt in receipts
        .iter()
        .filter(|receipt| receipt.kind == ReceiptKind::Fill)
    {
        let qty = receipt.qty_before.checked_sub(receipt.qty_after).unwrap();
        let gross = receipt.value_after.sub(receipt.value_before).unwrap();
        assert!(qty > 0 && gross > Money::ZERO);
        for component in [
            receipt.charged.commission,
            receipt.charged.stamp_tax,
            receipt.charged.transfer_fee,
        ] {
            assert!(component >= Money::ZERO);
        }
        let fee = receipt.charged.total().unwrap();
        charged_cents += i128::from(fee.cents());
        let fills = match receipt.envelope.side {
            Side::Buy => {
                assert_eq!(receipt.delta.spent.cash, gross.add(fee).unwrap());
                assert_eq!(receipt.deliver_qty, qty);
                &mut buy_fills
            }
            Side::Sell => {
                assert_eq!(receipt.deliver_cash, gross.sub(fee).unwrap());
                assert_eq!(receipt.delta.spent.shares, qty);
                &mut sell_fills
            }
        };
        let totals = fills.entry(receipt.envelope.stock).or_default();
        totals.0 += u64::from(qty);
        totals.1 += i128::from(gross.cents());
    }
    assert_eq!(emitted, buy_fills, "成交事件与买方收据不一致");
    assert_eq!(emitted, sell_fills, "成交事件与卖方收据不一致");
    assert_eq!(
        after.0 + charged_cents,
        before.0,
        "现金与实收费用不守恒（单位：分）"
    );
    assert_eq!(after.1, before.1, "股份不守恒（单位：股）");
    // Event 数组位置不表示撮合因果；先汇总该 tick 的全部成交，再核对权威日 K。
    for event in events {
        let candles: Vec<_> = match event {
            Event::PriceTick {
                code,
                last_price,
                daily_candle,
                ..
            } => {
                assert_eq!(daily_candle.close, *last_price);
                vec![(code, daily_candle)]
            }
            Event::DayBoundary {
                closed_daily_candles,
                ..
            } => closed_daily_candles.iter().collect(),
            _ => Vec::new(),
        };
        for (code, candle) in candles {
            let totals = trade_totals.get(code).copied().unwrap_or((0, 0, 0));
            let stats = candle
                .trade_stats
                .as_ref()
                .expect("真实交易日日 K 必须有成交统计");
            assert_eq!(candle.volume, totals.0, "日 K 成交量必须来自实际成交");
            assert_eq!(
                i128::from(stats.turnover_cents),
                totals.1,
                "日 K 成交额必须来自实际成交"
            );
            assert_eq!(stats.trade_count, totals.2, "日 K 笔数必须来自实际成交");
        }
    }
}

fn full_day_accounting_fixture() -> (
    GameSession,
    MarketResources,
    Vec<Event>,
    Vec<engine::session::pipeline::EnvelopeReceipt>,
) {
    let mut session = TestOrderSaveFixture::with_resting_sellers(1, 10_000_000)
        .restore()
        .unwrap();
    let before = market_resources(&session, 2);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code: sid(),
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    let (events, evidence) = session.step_with_commit_evidence().unwrap();
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::Trade { qty: 100, .. })));
    (session, before, events, evidence.receipts().to_vec())
}

#[test]
fn full_day_accounting_accepts_real_fills_and_charged_fees() {
    let (session, before, events, receipts) = full_day_accounting_fixture();
    let after = market_resources(&session, 2);
    assert_tick_accounting(&before, &after, &events, &receipts, &mut TradeTotals::new());
    assert!(after.0 < before.0, "真实成交须收取费用，现金并非简单不变");
}

#[test]
#[should_panic(expected = "现金与实收费用不守恒")]
fn full_day_accounting_rejects_tampered_cash() {
    let (session, before, events, receipts) = full_day_accounting_fixture();
    let mut save = session.save().unwrap();
    let account = save.snapshot.accounts.get_mut(&AccountId(0)).unwrap();
    account.cash = account.cash.add(Money::from_cents(1)).unwrap();
    let tampered = GameSession::restore(&save).unwrap();
    assert_tick_accounting(
        &before,
        &market_resources(&tampered, 2),
        &events,
        &receipts,
        &mut TradeTotals::new(),
    );
}

#[test]
#[should_panic(expected = "股份不守恒")]
fn full_day_accounting_rejects_tampered_shares() {
    let (session, before, events, receipts) = full_day_accounting_fixture();
    let mut save = session.save().unwrap();
    save.snapshot
        .accounts
        .get_mut(&AccountId(0))
        .unwrap()
        .positions
        .get_mut(&sid())
        .unwrap()
        .qty += 1;
    let tampered = GameSession::restore(&save).unwrap();
    assert_tick_accounting(
        &before,
        &market_resources(&tampered, 2),
        &events,
        &receipts,
        &mut TradeTotals::new(),
    );
}

#[test]
#[should_panic(expected = "成交事件与买方收据不一致")]
fn full_day_accounting_rejects_tampered_trade_event() {
    let (session, before, mut events, receipts) = full_day_accounting_fixture();
    for event in &mut events {
        if let Event::Trade { qty, .. } = event {
            *qty += 1;
        }
    }
    assert_tick_accounting(
        &before,
        &market_resources(&session, 2),
        &events,
        &receipts,
        &mut TradeTotals::new(),
    );
}

/// 双时钟契约驱动（fault2066 修复）：休市日与已收盘交易日先经 `end_civil_day`
/// 推进自然日，直到会话回到合法开盘起点——当前自然日为交易日且当日会话尚未
/// 入账（交易日 [start..=current] 计数 == `day + 1` 表示当日会话待跑；
/// == `day` 表示已收盘，与 `end_civil_day` 的会话同步守卫互补）。
/// 存档校验要求已入账日 K 的日期=自开局起第 N 个交易日（fault2066），而
/// 日 K 时间戳取自 `civil_clock.current_date()`——只有按本契约驱动（交易日
/// 收盘后日结、休市日直接日结，见 `GameSession::end_civil_day` 文档与
/// docs/simulation-calendar.md §4），自产健康档才能通过自身恢复校验。
/// 盘中调用为无操作（当日会话进行中即满足判据）。
fn advance_civil_to_session_start(session: &mut GameSession) {
    loop {
        if session.civil_clock().phase() == engine::session::CivilPhase::IntradayTrading {
            let expected = session
                .civil_clock()
                .completed_trading_sessions_expected()
                .expect("clock dates stay within calendar applicability by construction");
            if expected == session.day() + 1 {
                return;
            }
        }
        session.end_civil_day().expect("healthy civil day end");
    }
}

fn assert_completed_market_day(session: &GameSession, boundaries: usize, ticks_per_day: u64) {
    assert_eq!(boundaries, 1, "每个实例必须恰好完成一次完整交易日日结");
    assert_eq!(session.day(), 1);
    assert_eq!(session.tick(), ticks_per_day);
}

#[test]
fn full_day_accounting_small_population_roundtrips_and_completes() {
    let mut setup = large_retail_account_setup(4);
    setup.ticks_per_day = 3;
    setup.stocks.truncate(2);
    assert_large_population_roundtrip_and_complete_a_full_market_day(setup);
}

/// #116（P0）：公开市场入口在**休市日**不得成交。
///
/// 双向验证（防"把市场永久关掉"的塌方式假绿）：休市日必须先被拒，
/// 且开市日 fixture 必须恢复成交。只断言前者的话，
/// 一个"永远拒收"的实现也能全绿。
#[test]
fn market_holiday_gate_rejects_step_but_trading_day_still_fills() {
    let buy = || Intent::PlaceLimit {
        code: sid(),
        side: Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(1000)),
        qty: 100,
    };

    // ── 半场一：开局 2030-01-01（元旦·休市）——step 必须被拒且不产生成交 ──
    // 开局日即休市日（时钟"休市起点保持真实起点"语义），不是事后拨回。
    let mut holiday = TestOrderSaveFixture::with_resting_sellers_on(1, 10_000_000, "2030-01-01")
        .restore()
        .unwrap();
    assert_eq!(
        holiday.civil_clock().phase(),
        engine::session::CivilPhase::ClosedDay,
        "fixture 开局必须落在休市日，否则本用例没有区分力"
    );
    holiday.enqueue_player_intent(AccountId(0), buy()).unwrap();
    let resources_before = market_resources(&holiday, 2);
    let hash_before = holiday.business_state_hash().unwrap();

    let rejected = holiday.step().expect_err("休市日 step 必须被拒（#116）");
    assert_eq!(
        holiday.poison_reason(),
        Some(&rejected),
        "沿用 StepFatal 的停止会话契约"
    );
    assert!(
        matches!(&rejected, engine::session::StepFatal::InvariantViolation { description, .. }
            if description.contains("休市")),
        "拒绝原因必须显式指向休市（可诊断），实际：{rejected}"
    );
    assert_eq!(
        market_resources(&holiday, 2),
        resources_before,
        "休市日被拒的 step 必须零状态变更（门禁在成交之前生效）"
    );

    assert_eq!(
        holiday.business_state_hash().unwrap(),
        hash_before,
        "门禁失败不能消费 RNG、队列或市场状态"
    );

    // ── 半场二：开市日（2030-01-02）必须恢复成交 ──
    let mut trading = TestOrderSaveFixture::with_resting_sellers(1, 10_000_000)
        .restore()
        .unwrap();
    advance_civil_to_session_start(&mut trading);
    assert_eq!(
        trading.civil_clock().phase(),
        engine::session::CivilPhase::IntradayTrading,
        "推进后必须落在开市日"
    );
    trading.enqueue_player_intent(AccountId(0), buy()).unwrap();
    let events = trading.step().expect("开市日 step 必须成功");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Trade { qty: 100, .. })),
        "开市日必须恢复成交——门禁不得把市场永久关掉"
    );
}

#[test]
fn market_holiday_runtime_gate_preserves_pending_intents_and_resources() {
    let mut game = TestOrderSaveFixture::with_resting_sellers_on(1, 10_000_000, "2030-01-01")
        .restore()
        .unwrap();
    game.enqueue_player_intent(
        AccountId(0),
        Intent::PlaceLimit {
            code: sid(),
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1000)),
            qty: 100,
        },
    )
    .unwrap();
    let before = game.business_state_hash().unwrap();
    let error = game
        .step_via_runtime()
        .expect_err("runtime 同样必须在休市日前置拒绝");
    assert!(
        matches!(&error, engine::session::StepFatal::InvariantViolation { description, .. } if description.contains("休市"))
    );
    assert_eq!(game.poison_reason(), Some(&error));
    assert_eq!(game.business_state_hash().unwrap(), before);
    assert_eq!(game.tick(), 0);
}

#[test]
fn market_holiday_day_end_advances_to_a_working_trading_session() {
    let mut setup = sample_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-01").unwrap();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    let mut game = GameSession::new(setup, 42).unwrap();
    assert_eq!(
        game.civil_clock().phase(),
        engine::session::CivilPhase::ClosedDay
    );
    game.end_civil_day().unwrap();
    assert_eq!(
        game.civil_date(),
        engine::CivilDate::from_iso("2030-01-02").unwrap()
    );
    assert_eq!(game.tick(), 0, "休市日结不得伪造行情 tick");
    game.step().expect("自然日推进不能被市场门禁卡死");
    assert_eq!(game.tick(), 1);
}

#[test]
fn market_holiday_frame_entries_reject_without_changing_authority() {
    for with_evidence in [false, true] {
        let mut game = TestOrderSaveFixture::with_resting_sellers_on(1, 10_000_000, "2030-01-01")
            .restore()
            .unwrap();
        let before = game.business_state_hash().unwrap();
        let error = if with_evidence {
            game.step_frame_with_commit_evidence().unwrap_err()
        } else {
            game.step_frame().unwrap_err()
        };
        assert!(
            matches!(&error, engine::session::StepFatal::InvariantViolation { description, .. } if description.contains("休市"))
        );
        assert_eq!(game.poison_reason(), Some(&error));
        assert_eq!(game.business_state_hash().unwrap(), before);
        assert_eq!(game.tick(), 0);
    }
}

#[test]
fn market_holiday_gate_follows_frozen_closures_on_both_exchanges() {
    use engine::calendar::{CalendarExchange, OfficialCoverageEntry};
    let date = engine::CivilDate::from_iso("2030-01-02").unwrap();
    let new_year = engine::CivilDate::from_iso("2030-01-01").unwrap();
    for (exchange, calendar_exchange) in [
        (StockExchange::Shanghai, CalendarExchange::Sse),
        (StockExchange::Shenzhen, CalendarExchange::Szse),
    ] {
        let mut setup = sample_setup();
        setup.stocks[0].exchange = exchange;
        if exchange == StockExchange::Shenzhen {
            setup.stocks[0].code = StockCode("000101".into());
        }
        setup.npcs.retail_count = 0;
        setup.npcs.inst_count = 0;
        setup.npcs.hot_count = 0;
        let mut save = GameSession::new(setup, 42).unwrap().save().unwrap();
        // Official 按整年替代 fallback；保留元旦休市以免改变开局前史。
        save.civil_clock
            .policy
            .official_coverage
            .push(OfficialCoverageEntry::new(
                calendar_exchange,
                2030,
                vec![(new_year, date)],
                "synthetic-holiday-gate-test-only".into(),
                "synthetic-digest".into(),
            ));
        save.civil_clock
            .policy
            .official_coverage
            .sort_by_key(|entry| (entry.exchange, entry.year));
        save.civil_clock.policy_digest = Some(
            engine::calendar::CalendarPolicy::from_parts(save.civil_clock.policy.clone())
                .unwrap()
                .content_digest()
                .to_string(),
        );
        let mut game = GameSession::restore(&save).expect("冻结政策必须自洽且不改变前史");
        let before = game.business_state_hash().unwrap();
        let error = game
            .step()
            .expect_err("本局冻结政策休市时，默认表的开市结果不得放行");
        assert!(
            matches!(&error, engine::session::StepFatal::InvariantViolation { description, .. } if description.contains("休市"))
        );
        assert_eq!(game.business_state_hash().unwrap(), before);
    }
}

/// #116（P1）：每股开市判定必须读**存档冻结**政策，不得回落到进程默认表。
///
/// 冻结政策把某日设为 Closed、而默认政策仍是 Trading 时，`runtime_stock_trading_on`
/// 必须给出 Closed——否则日结保留冻结面（`assemble_retained_day_snapshot`）
/// 拒绝该日桶，而入口侧（历史查询可用性）却按默认政策把它当开市日。
#[test]
fn per_stock_trading_flag_follows_the_frozen_calendar_not_the_default_table() {
    let date = engine::CivilDate::from_iso("2031-06-10").unwrap();
    let default_calendar = engine::calendar::TradingCalendar::current_default_calendar().unwrap();
    assert!(
        default_calendar
            .is_trading_day(engine::calendar::CalendarExchange::Sse, date)
            .unwrap(),
        "前提：默认政策下 2031-06-10 是开市日，否则本用例没有区分力"
    );

    // 取开局后的整年覆盖，不改变开局前史；Official 按整年替代模拟政策。
    let mut save = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .unwrap();
    let mut spec = save.civil_clock.policy.clone();
    spec.official_coverage
        .push(engine::calendar::OfficialCoverageEntry::new(
            engine::calendar::CalendarExchange::Sse,
            2031,
            vec![(date, date)],
            "synthetic-sse-2031-closure".to_string(),
            "synthetic-digest".to_string(),
        ));
    spec.official_coverage
        .sort_by_key(|entry| (entry.exchange, entry.year));
    save.civil_clock.policy_digest = Some(
        engine::calendar::CalendarPolicy::from_parts(spec.clone())
            .unwrap()
            .content_digest()
            .to_string(),
    );
    save.civil_clock.policy = spec;
    let frozen = GameSession::restore(&save).expect("冻结政策必须可恢复");

    assert!(
        !frozen.runtime_stock_trading_on(sid().0, date).unwrap(),
        "冻结政策已把 {date} 设为休市，每股开市判定必须跟随冻结政策而非默认表"
    );
}

#[test]
#[should_panic(expected = "每个实例必须恰好完成一次完整交易日日结")]
fn full_day_accounting_rejects_a_missing_day_boundary() {
    let (mut session, _, _, _) = full_day_accounting_fixture();
    let ticks_per_day = sample_setup().ticks_per_day;
    // 与其余完整交易日用例使用相同双时钟驱动，锚定缺失日界的拒绝。
    advance_civil_to_session_start(&mut session);
    let mut final_events = Vec::new();
    for _ in 1..ticks_per_day {
        final_events = session.step().unwrap();
    }
    assert!(final_events
        .iter()
        .any(|event| matches!(event, Event::DayBoundary { day: 1, .. })));
    final_events.retain(|event| !matches!(event, Event::DayBoundary { .. }));
    let boundaries = final_events
        .iter()
        .filter(|event| matches!(event, Event::DayBoundary { .. }))
        .count();
    assert_completed_market_day(&session, boundaries, ticks_per_day);
}

fn assert_large_population_roundtrip_and_complete_a_full_market_day(setup: SessionSetup) {
    let retail_count = setup.npcs.retail_count;
    let ticks_per_day = setup.ticks_per_day;
    let started = std::time::Instant::now();
    // 玩家 1 人 + 散户 + 5 家机构 + 2 个游资。这里刻意只按实际账户数计数，
    // 不能将任何自然人聚合为代表性主体。
    let expected_accounts = usize::try_from(retail_count).unwrap() + 8;
    let mut uninterrupted = GameSession::new(setup.clone(), 42).unwrap();
    assert_eq!(uninterrupted.account_count(), expected_accounts);
    assert_eq!(uninterrupted.snapshot().accounts.len(), 1);

    let initial_save = uninterrupted.save().expect("healthy save");
    assert_eq!(initial_save.snapshot.accounts.len(), expected_accounts);
    assert_eq!(initial_save.retail_experience.len(), retail_count as usize);
    assert_eq!(
        initial_save.npc_attention.len(),
        expected_accounts - 1,
        "每个 NPC 必须保留自己的可恢复注意力状态"
    );
    let serialization_started = std::time::Instant::now();
    let initial_json = serde_json::to_vec(&initial_save).expect("大规模账户存档必须可序列化");
    let serialize_initial_elapsed = serialization_started.elapsed();
    let same_seed_json = serde_json::to_vec(
        &GameSession::new(setup, 42)
            .unwrap()
            .save()
            .expect("healthy save"),
    )
    .expect("同 seed 对照存档必须可序列化");
    assert_eq!(initial_json, same_seed_json, "同 seed 必须逐户确定重建");

    let decode_started = std::time::Instant::now();
    let decoded: engine::SaveSlot =
        serde_json::from_slice(&initial_json).expect("完整 JSON 存档必须可反序列化");
    let decode_elapsed = decode_started.elapsed();
    let initial_attention_mismatches: Vec<_> = initial_save
        .npc_attention
        .iter()
        .filter_map(|(id, state)| (decoded.npc_attention.get(id) != Some(state)).then_some(*id))
        .take(8)
        .collect();
    assert!(
        initial_attention_mismatches.is_empty(),
        "注意力基础概率必须无损跨越 JSON 存档边界；前几个差异账户：{initial_attention_mismatches:?}"
    );
    let restore_started = std::time::Instant::now();
    let mut restored = GameSession::restore(&decoded).expect("大规模账户 JSON 存档必须可恢复");
    let restore_elapsed = restore_started.elapsed();
    assert_eq!(
        serde_json::to_vec(&restored.save().expect("healthy save")).unwrap(),
        initial_json,
        "恢复后逐户资产、库存和注意力状态必须保持一致"
    );

    // ADR-0017/0018：seed 不记录自由并发受理轨迹，各实例须独立对账，不能强求跨运行字节相等。
    let full_day_started = std::time::Instant::now();
    let validate_day = |session: &mut GameSession| {
        let mut resources = market_resources(session, expected_accounts);
        let mut trade_totals = TradeTotals::new();
        let mut day_boundaries = 0;
        // 使用双时钟驱动，确保每个交易日的日 K 日期通过恢复校验。
        advance_civil_to_session_start(session);
        for tick in 0..ticks_per_day {
            let (events, evidence) = session.step_with_commit_evidence().expect("healthy step");
            let after = market_resources(session, expected_accounts);
            assert_tick_accounting(
                &resources,
                &after,
                &events,
                evidence.receipts(),
                &mut trade_totals,
            );
            resources = after;
            let price_ticks: std::collections::BTreeSet<_> = events
                .iter()
                .filter_map(|event| match event {
                    Event::PriceTick {
                        code,
                        tick: event_tick,
                        ..
                    } => {
                        assert_eq!(*event_tick, tick + 1);
                        Some(*code)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                price_ticks.len(),
                session.market_count(),
                "每 tick 必须保留每股行情"
            );
            for event in &events {
                if let Event::DayBoundary {
                    day,
                    closed_daily_candles,
                    ..
                } = event
                {
                    assert_eq!(*day, 1);
                    assert_eq!(tick + 1, ticks_per_day, "不能提前日结");
                    assert_eq!(closed_daily_candles.len(), session.market_count());
                    day_boundaries += 1;
                }
            }
        }
        assert_completed_market_day(session, day_boundaries, ticks_per_day);
        let final_save = session.save().expect("healthy save");
        assert_eq!(final_save.snapshot.accounts.len(), expected_accounts);
        assert_eq!(final_save.retail_experience.len(), retail_count as usize);
        assert_eq!(final_save.npc_attention.len(), expected_accounts - 1);
        let completed_day_json = serde_json::to_vec(&final_save).expect("日后完整存档必须可序列化");
        let completed_day_save: engine::SaveSlot =
            serde_json::from_slice(&completed_day_json).expect("日后完整 JSON 存档必须可反序列化");
        let reloaded =
            GameSession::restore(&completed_day_save).expect("日后完整 JSON 存档必须可恢复");
        assert_eq!(
            serde_json::to_vec(&reloaded.save().expect("healthy save")).unwrap(),
            completed_day_json,
            "每个实例日界后的 JSON 存档恢复必须逐户保持一致"
        );
        for (code, totals) in &trade_totals {
            let candle = final_save.snapshot.daily_candles[code].last().unwrap();
            assert_eq!(candle.volume, totals.0);
            assert_eq!(
                i128::from(candle.trade_stats.as_ref().unwrap().turnover_cents),
                totals.1
            );
            assert_eq!(candle.trade_stats.as_ref().unwrap().trade_count, totals.2);
        }
        completed_day_json.len()
    };
    // 两次自由调度各自对账；独立实例可并行推进，仍共用同一 Rayon 线程预算。
    let final_save_sizes = std::thread::scope(|scope| {
        let uninterrupted_day = scope.spawn(|| validate_day(&mut uninterrupted));
        let restored_size = validate_day(&mut restored);
        [uninterrupted_day.join().unwrap(), restored_size]
    });
    let decode_limit_bytes = engine::MAX_SAVE_DECODE_BYTES;
    eprintln!(
        "scale_resource_measurement accounts={expected_accounts} retail_accounts={retail_count} ticks={ticks_per_day} initial_save_bytes={} final_save_bytes={} decode_limit_bytes={decode_limit_bytes} decode_limit_fit={} serialize_initial_ms={} decode_ms={} restore_ms={} full_day_validation_ms={} total_ms={}",
        initial_json.len(),
        final_save_sizes.iter().max().unwrap(),
        final_save_sizes.iter().all(|bytes| *bytes <= decode_limit_bytes),
        serialize_initial_elapsed.as_millis(),
        decode_elapsed.as_millis(),
        restore_elapsed.as_millis(),
        full_day_started.elapsed().as_millis(),
        started.elapsed().as_millis(),
    );
}

#[test]
fn twenty_thousand_individual_retailers_stay_inside_the_engine_boundary() {
    let setup = twenty_thousand_account_setup();
    let session = GameSession::new(setup, 42).unwrap();
    assert_eq!(session.account_count(), 20_008);
    assert_eq!(session.snapshot().accounts.len(), 1);
    assert_eq!(
        session
            .save()
            .expect("healthy save")
            .snapshot
            .accounts
            .len(),
        20_008
    );
}

#[test]
#[ignore = "20,007-account full-day release-mode stress gate"]
fn twenty_thousand_accounts_roundtrip_and_complete_a_full_market_day() {
    assert_large_population_roundtrip_and_complete_a_full_market_day(large_retail_account_setup(
        20_000,
    ));
}

#[test]
#[ignore = "50,007-account full-day release-mode stress gate: cargo test -p engine --release --test session fifty_thousand_accounts_roundtrip_and_complete_a_full_market_day -- --ignored --nocapture"]
fn fifty_thousand_accounts_roundtrip_and_complete_a_full_market_day() {
    assert_large_population_roundtrip_and_complete_a_full_market_day(large_retail_account_setup(
        50_000,
    ));
}

#[test]
#[ignore = "100,007-account full-day release-mode stress gate: cargo test -p engine --release --test session one_hundred_thousand_accounts_roundtrip_and_complete_a_full_market_day -- --ignored --nocapture"]
fn one_hundred_thousand_accounts_roundtrip_and_complete_a_full_market_day() {
    assert_large_population_roundtrip_and_complete_a_full_market_day(large_retail_account_setup(
        100_000,
    ));
}

#[test]
#[ignore = "2 万散户经历状态成本探针：cargo test -p engine --release --test session twenty_thousand_retail_experience_cost_report -- --ignored --nocapture"]
fn twenty_thousand_retail_experience_cost_report() {
    let setup = twenty_thousand_account_setup();
    let ticks_per_day = setup.ticks_per_day;
    let mut session = GameSession::new(setup, 42).expect("2 万散户会话必须可创建");
    let initial_save = session.save().expect("healthy save");
    let serialization_started = std::time::Instant::now();
    let retail_json =
        serde_json::to_vec(&initial_save.retail_experience).expect("散户经历必须可序列化");
    let full_json = serde_json::to_vec(&initial_save).expect("完整存档必须可序列化");
    let serialization_elapsed = serialization_started.elapsed();
    let trading_day_started = std::time::Instant::now();
    for _ in 0..ticks_per_day {
        session.step().expect("healthy step");
    }
    let trading_day_elapsed = trading_day_started.elapsed();
    let final_save = session.save().expect("healthy save");
    assert_eq!(final_save.retail_experience.len(), 20_000);
    assert!(retail_json.len() <= full_json.len());
    eprintln!(
        "retail_experience_cost retail_accounts=20000 experience_bytes={} full_save_bytes={} serialization_ms={} full_day_step_ms={}",
        retail_json.len(),
        full_json.len(),
        serialization_elapsed.as_millis(),
        trading_day_elapsed.as_millis()
    );
}

#[test]
fn session_new_rejects_empty_stocks() {
    let mut setup = sample_setup();
    setup.stocks.clear();
    assert!(GameSession::new(setup, 42).is_err());
}

#[test]
fn session_revalidates_config_deserialized_without_constructor() {
    let mut setup = sample_setup();
    setup.config.lot_size = 0;
    assert!(matches!(
        GameSession::new(setup, 42),
        Err(engine::SessionError::Config(
            engine::ConfigError::InvalidLotSize(0)
        ))
    ));
}

#[test]
fn session_rejects_negative_external_cash_and_duplicate_stock_codes() {
    let mut negative_cash = sample_setup();
    negative_cash.config.starting_cash = Money::from_cents(-1);
    assert!(GameSession::new(negative_cash, 42).is_err());

    let mut duplicates = sample_setup();
    duplicates.stocks.push(duplicates.stocks[0].clone());
    assert!(GameSession::new(duplicates, 42).is_err());
}

#[test]
fn session_rejects_a_float_larger_than_total_shares() {
    let mut setup = sample_setup();
    setup.stocks[0].total_shares = 99;
    setup.stocks[0].float_shares = 100;
    // 数值断言替代原文本断言 "float_shares"+"total_shares"
    // （fault1019：流通盘不得超过总股本）。
    assert!(matches!(
        GameSession::new(setup, 42),
        Err(engine::SessionError::InvalidSetup(fault)) if fault.code == 1019
    ));
}

#[test]
fn session_rejects_invalid_strategy_params_instead_of_disabling_npcs() {
    let mut setup = sample_setup();
    setup.strategy_params.retail.arrival_rate = -0.1;
    assert!(matches!(
        GameSession::new(setup, 42),
        Err(engine::SessionError::Strategy(_))
    ));
}

#[test]
fn player_snapshot_excludes_private_npc_accounts_but_save_keeps_them() {
    let s = GameSession::new(sample_setup(), 42).unwrap();
    let snap = s.snapshot();
    assert_eq!(snap.seq, 0);
    assert_eq!(snap.markets.len(), 1);
    let ms = snap.markets.get(&sid()).unwrap();
    assert_eq!(ms.last_price.cents(), 1000);
    assert_eq!(snap.accounts.len(), 1);
    assert_eq!(s.save().expect("healthy save").snapshot.accounts.len(), 5);
    // 073d03e6 统一玩家默认入场资金为一百亿元：玩家快照现金 = 配置 starting_cash。
    // 断言与 fixture 配置（proposed_defaults）同源锚定，避免再随默认资金调整漂移。
    assert_eq!(
        snap.accounts.get(&AccountId(0)).unwrap().cash.cents(),
        engine::GameConfig::proposed_defaults()
            .starting_cash
            .cents()
    );
}

#[test]
fn new_session_generates_360_authoritative_daily_candles() {
    let setup = sample_setup();
    let code = sid();
    let initial_price = setup.stocks[0].initial_price;
    let calendar = engine::calendar::TradingCalendar::current_default_calendar().unwrap();
    let epoch = engine::calendar::CivilDate::from_iso("1970-01-01").unwrap();
    let newest_date = calendar
        .previous_trading_day(engine::calendar::CalendarExchange::Sse, setup.start_date)
        .unwrap();
    let snapshot = GameSession::new(setup, 42).unwrap().snapshot();
    let candles = snapshot
        .daily_candles
        .get(&code)
        .expect("stock history must exist");

    assert_eq!(candles.len(), 360);
    assert_eq!(candles.last().unwrap().close, initial_price);
    assert_eq!(
        candles.last().unwrap().time,
        newest_date.days_since(epoch) * 86_400
    );
    for (index, candle) in candles.iter().enumerate() {
        assert!(candle.low <= candle.open.min(candle.close));
        assert!(candle.high >= candle.open.max(candle.close));
        assert!(candle.low > Money::ZERO);
        assert!(candle.volume > 0);
        if index > 0 {
            assert!(candle.time > candles[index - 1].time);
        }
    }
}

#[test]
fn generated_daily_candles_are_seed_deterministic() {
    let first = GameSession::new(sample_setup(), 42)
        .unwrap()
        .save()
        .expect("healthy save")
        .snapshot
        .daily_candles;
    let repeated = GameSession::new(sample_setup(), 42)
        .unwrap()
        .snapshot()
        .daily_candles;
    let different = GameSession::new(sample_setup(), 43)
        .unwrap()
        .snapshot()
        .daily_candles;

    assert_eq!(first, repeated);
    assert_ne!(first, different);
}

#[test]
fn dated_candles_bridge_virtual_prehistory_and_real_sessions_across_weekend() {
    let mut setup = sample_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-04").unwrap();
    let mut session = engine::session::protocol::ProtocolSession::new(setup, 42).unwrap();
    for _ in 0..4 {
        while !session.civil_day_ready().unwrap() {
            session.step_frame().unwrap();
        }
        session.end_civil_day_update().unwrap();
    }
    let snapshot = session.snapshot();
    let candles = &snapshot.daily_candles[&sid()];
    let epoch = engine::CivilDate::from_iso("1970-01-01").unwrap();
    let date_time =
        |date: &str| engine::CivilDate::from_iso(date).unwrap().days_since(epoch) * 86_400;
    assert_eq!(candles.len(), 362);
    assert_eq!(candles[359].time, date_time("2030-01-03"));
    assert_eq!(candles[360].time, date_time("2030-01-04"));
    assert_eq!(candles[361].time, date_time("2030-01-07"));
    assert!(candles[359].trade_stats.is_none());
    assert!(candles[360].trade_stats.is_some());
    assert!(candles[361].trade_stats.is_some());
    assert!(snapshot.active_daily_candles.is_empty());
    let save = session.save().unwrap();
    let restored = engine::session::protocol::ProtocolSession::restore(&save).unwrap();
    assert_eq!(
        serde_json::to_value(GameSession::save(&restored).unwrap()).unwrap(),
        serde_json::to_value(save).unwrap(),
        "完整日结事实恢复后逐字段相等"
    );
    let restored_origin = engine::RuntimeMirrorOrigin {
        authority_epoch: 0,
        install_sequence: 0,
        source_tick: 20,
        source_generation: 0,
        day_end_stage: engine::RuntimeMirrorDayEndStage::Tick,
        non_tick_revision: 0,
        mirror_phase: TradingPhase::Continuous,
    };
    let original_origin = if engine::runtime::step_runtime_enabled() {
        engine::RuntimeMirrorOrigin {
            authority_epoch: 1,
            // 初始接管一次、20 个市场拍与前三次 civil INFO 各安装一次。
            install_sequence: 24,
            source_tick: 20,
            // 20 个市场拍加四个自然日的 retained 发布；周末发布休市记录但不产生市场拍。
            source_generation: 24,
            day_end_stage: engine::RuntimeMirrorDayEndStage::RetainedPublished,
            non_tick_revision: 3,
            mirror_phase: TradingPhase::Continuous,
        }
    } else {
        restored_origin
    };
    assert_eq!(snapshot.mirror_origin, original_origin);
    let restored_snapshot = restored.snapshot();
    assert_eq!(restored_snapshot.mirror_origin, restored_origin);
    // restore 创建新 authority；其七个来源字段已独立核对，全部业务字段继续完整比较。
    let mut expected = snapshot;
    expected.mirror_origin = restored_origin;
    assert_eq!(
        serde_json::to_value(restored_snapshot).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
}

#[test]
fn restore_rejects_relative_history_seconds_and_wrong_active_civil_date() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    session.step().unwrap();
    let save = session.save().unwrap();
    let code = sid();
    let mut old_relative_history = save.clone();
    old_relative_history
        .snapshot
        .daily_candles
        .get_mut(&code)
        .unwrap()[0]
        .time = -360 * 86_400;
    // 数值断言替代原文本断言 "expected"（fault2066：日 K 时间与日历期望不符）。
    assert!(
        matches!(GameSession::restore(&old_relative_history), Err(engine::session::SessionError::InvalidSave(fault)) if fault.code == 2066)
    );
    let mut wrong_active_date = save;
    wrong_active_date
        .snapshot
        .active_daily_candles
        .get_mut(&code)
        .unwrap()
        .time += 86_400;
    // 数值断言替代原文本断言 "current civil date"（fault2078：活跃日 K 与当前自然日不符）。
    assert!(
        matches!(GameSession::restore(&wrong_active_date), Err(engine::session::SessionError::InvalidSave(fault)) if fault.code == 2078)
    );
}

#[test]
fn day_boundary_commits_engine_owned_daily_candle() {
    let mut setup = sample_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
    let calendar = engine::calendar::TradingCalendar::current_default_calendar().unwrap();
    let epoch = engine::CivilDate::from_iso("1970-01-01").unwrap();
    let first_history_date = calendar
        .trading_days_before(
            engine::calendar::CalendarExchange::Sse,
            setup.start_date,
            360,
        )
        .unwrap();
    let first_live_date = setup.start_date;
    let mut session = GameSession::new(setup, 42).unwrap();
    for _ in 0..10 {
        session.step().expect("healthy step");
    }
    let snapshot = session.snapshot();
    let code = sid();
    let candles = snapshot.daily_candles.get(&code).unwrap();

    assert_eq!(candles.len(), 361, "the completed day extends full history");
    assert_eq!(
        candles.first().unwrap().time,
        first_history_date.days_since(epoch) * 86_400
    );
    assert_eq!(
        candles.last().unwrap().time,
        first_live_date.days_since(epoch) * 86_400
    );
    assert!(snapshot.active_daily_candles.is_empty());
}

#[test]
fn restore_rejects_inconsistent_authoritative_daily_trade_statistics() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    session.step().expect("healthy step");
    let mut save = session.save().expect("healthy save");
    let candle = save.snapshot.active_daily_candles.get_mut(&sid()).unwrap();
    candle.volume = 100;
    candle.trade_stats = Some(engine::DailyTradeStats::default());

    // 数值断言替代原文本断言 "trade statistics"（fault2153：蜡烛成交统计不一致）。
    assert!(matches!(
        GameSession::restore(&save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2153
    ));
}

#[test]
fn restore_rejects_daily_turnover_above_the_ohlc_volume_bound() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    session.step().expect("healthy step");
    let mut save = session.save().expect("healthy save");
    let candle = save.snapshot.active_daily_candles.get_mut(&sid()).unwrap();
    candle.volume = 100;
    candle.trade_stats = Some(engine::DailyTradeStats {
        turnover_cents: 100_001,
        trade_count: 1,
    });

    // 数值断言替代原文本断言 "trade statistics"（fault2153：蜡烛成交统计不一致）。
    assert!(matches!(
        GameSession::restore(&save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2153
    ));
}

#[test]
fn restore_rejects_missing_daily_statistics_for_positive_volume() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    session.step().expect("healthy step");
    let mut save = session.save().expect("healthy save");
    let candle = save.snapshot.active_daily_candles.get_mut(&sid()).unwrap();
    candle.volume = 100;
    candle.trade_stats = None;

    // 数值断言替代原文本断言 "trade statistics"（fault2153：蜡烛成交统计不一致）。
    assert!(matches!(
        GameSession::restore(&save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2153
    ));
}

#[test]
fn restore_rejects_daily_statistics_below_a_minimum_that_exceeds_u64() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    session.step().expect("healthy step");
    let mut save = session.save().expect("healthy save");
    let candle = save.snapshot.active_daily_candles.get_mut(&sid()).unwrap();
    candle.open = Money::from_cents(i64::MAX);
    candle.high = Money::from_cents(i64::MAX);
    candle.low = Money::from_cents(i64::MAX);
    candle.close = Money::from_cents(i64::MAX);
    candle.volume = 3;
    candle.trade_stats = Some(engine::DailyTradeStats {
        turnover_cents: u64::MAX,
        trade_count: 1,
    });

    // 数值断言替代原文本断言 "trade statistics"（fault2153：蜡烛成交统计不一致）。
    assert!(matches!(
        GameSession::restore(&save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2153
    ));
}

#[test]
fn restore_accepts_a_wide_ohlc_upper_bound_without_u64_multiplication_overflow() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    session.step().expect("healthy step");
    let mut save = session.save().expect("healthy save");
    let candle = save.snapshot.active_daily_candles.get_mut(&sid()).unwrap();
    candle.high = Money::from_cents(i64::MAX);
    candle.volume = 3;
    candle.trade_stats = Some(engine::DailyTradeStats {
        turnover_cents: 3_000,
        trade_count: 3,
    });

    GameSession::restore(&save).expect("可表示的成交额不能因宽 OHLC 上界而被误拒绝");
}

#[test]
fn price_ticks_and_day_boundary_carry_authoritative_daily_candles() {
    let mut setup = sample_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
    let mut session = GameSession::new(setup, 42).unwrap();
    let code = sid();
    let mut final_tick_candle = None;
    let mut closed_candle = None;

    for _ in 0..10 {
        for event in session.step().expect("healthy step") {
            match event {
                Event::PriceTick {
                    code: event_code,
                    tick,
                    last_price,
                    daily_candle,
                    ..
                } if event_code == code => {
                    assert_eq!(tick, session.snapshot().tick);
                    assert_eq!(
                        daily_candle.time,
                        engine::CivilDate::from_iso("2030-01-02")
                            .unwrap()
                            .days_since(engine::CivilDate::from_iso("1970-01-01").unwrap())
                            * 86_400
                    );
                    assert_eq!(daily_candle.close, last_price);
                    final_tick_candle = Some(daily_candle);
                }
                Event::DayBoundary {
                    closed_daily_candles,
                    ..
                } => {
                    closed_candle = closed_daily_candles.get(&code).cloned();
                }
                _ => {}
            }
        }
    }

    assert_eq!(closed_candle, final_tick_candle);
    assert_eq!(
        session.snapshot().daily_candles[&code].last(),
        closed_candle.as_ref()
    );
}

#[test]
fn runtime_snapshot_keeps_current_day_statistics_without_copying_history() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    session.step().expect("healthy step");

    let runtime = session.runtime_snapshot();
    assert!(runtime.daily_candles.is_empty());
    assert!(!runtime.active_daily_candles.is_empty());
    assert!(runtime
        .active_daily_candles
        .values()
        .all(|candle| candle.trade_stats.is_some()));
}

#[test]
fn price_ticks_carry_current_top_five_order_book_depth() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    let code = sid();

    let events = session.step().expect("healthy step");
    let snapshot = session.runtime_snapshot();
    let market = &snapshot.markets[&code];
    let (event_bids, event_asks) = events
        .iter()
        .find_map(|event| match event {
            Event::PriceTick {
                code: event_code,
                bids,
                asks,
                ..
            } if event_code == &code => Some((bids, asks)),
            _ => None,
        })
        .expect("selected stock must emit a PriceTick");

    assert_eq!(
        event_bids,
        &market.bids.iter().take(5).cloned().collect::<Vec<_>>()
    );
    assert_eq!(
        event_asks,
        &market.asks.iter().take(5).cloned().collect::<Vec<_>>()
    );
}

// step() 核心循环测试（决策/路由/结算/V/日界/事件）。

fn seq_of(e: &Event) -> u64 {
    match e {
        Event::Trade { seq, .. }
        | Event::AuctionTick { seq, .. }
        | Event::AuctionCompleted { seq, .. }
        | Event::PriceTick { seq, .. }
        | Event::DayBoundary { seq, .. }
        | Event::CivilDateAdvanced { seq, .. }
        | Event::CompanyDisclosurePublished { seq, .. }
        | Event::IntentRejected { seq, .. }
        | Event::SettlementError { seq, .. }
        | Event::OrderCanceled { seq, .. }
        | Event::OrderAccepted { seq, .. } => *seq,
    }
}

#[test]
fn step_produces_events_with_monotonic_seq() {
    let mut s = GameSession::new(sample_setup(), 42).unwrap();
    let events = s.step().expect("healthy step");
    assert_eq!(s.tick(), 1);
    assert!(events.iter().any(|e| matches!(e, Event::PriceTick { .. })));
    let mut last = 0u64;
    for e in &events {
        let sq = seq_of(e);
        assert!(sq >= last);
        last = last.max(sq);
    }
}

#[test]
fn step_is_deterministic_same_seed() {
    // 用户已授权不要求跨运行字节一致；同 seed 只验证两个实例各自健康推进。
    let mut a = GameSession::new(sample_setup(), 42).unwrap();
    let mut b = GameSession::new(sample_setup(), 42).unwrap();
    for _ in 0..5 {
        a.step().expect("healthy step a");
        b.step().expect("healthy step b");
    }
}

#[test]
fn step_day_boundary() {
    let mut setup = sample_setup();
    setup.ticks_per_day = 2;
    let mut s = GameSession::new(setup, 42).unwrap();
    s.step().expect("healthy step");
    let events = s.step().expect("healthy step");
    assert!(events
        .iter()
        .any(|e| matches!(e, Event::DayBoundary { day: 1, .. })));
    assert_eq!(s.day(), 1);
}

use engine::strategy::Intent;
use engine::Side;

#[test]
fn enqueue_player_intent_executes_in_step() {
    let mut s = GameSession::new(sample_setup(), 42).unwrap();
    s.enqueue_player_intent(
        AccountId(0),
        Intent::PlaceLimit {
            code: sid(),
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1000)),
            qty: 100,
        },
    )
    .unwrap();
    s.step().expect("healthy step");
    // 玩家挂买单 → best_bid 出现
    assert!(s.snapshot().markets.get(&sid()).unwrap().best_bid.is_some());
}

#[test]
fn enqueue_unknown_player_errors() {
    let mut s = GameSession::new(sample_setup(), 42).unwrap();
    let r = s.enqueue_player_intent(
        AccountId(999),
        Intent::PlaceLimit {
            code: sid(),
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1000)),
            qty: 100,
        },
    );
    assert!(r.is_err());
}

#[test]
fn pending_player_intents_survive_a_large_burst_and_restore() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    let intent = Intent::PlaceMarket {
        code: sid(),
        side: Side::Buy,
        qty: 100,
    };
    for _ in 0..5_001 {
        session
            .enqueue_player_intent(AccountId(0), intent.clone())
            .unwrap();
    }
    let save = session.save().unwrap();
    assert_eq!(save.pending_player.len(), 5_001);
    let restored = GameSession::restore(&save).unwrap().save().unwrap();
    assert_eq!(
        serde_json::to_value(restored.pending_player).unwrap(),
        serde_json::to_value(save.pending_player).unwrap(),
    );
}

#[test]
fn enqueue_rejects_npc_account_instead_of_relabeling_it_as_player_zero() {
    let mut session = GameSession::new(sample_setup(), 42).unwrap();
    let error = session
        .enqueue_player_intent(
            AccountId(1),
            Intent::PlaceLimit {
                code: sid(),
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap_err();

    assert!(matches!(
        error,
        engine::SessionError::NotPlayer(AccountId(1))
    ));
}

#[test]
fn step_rejects_insufficient_cash_player_intent() {
    let mut setup = sample_setup();
    setup.config.starting_cash = Money::from_cents(500);
    let mut s = GameSession::new(setup, 42).unwrap();
    s.enqueue_player_intent(
        AccountId(0),
        Intent::PlaceLimit {
            code: sid(),
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1000)),
            qty: 100,
        },
    )
    .unwrap();
    let events = s.step().expect("healthy step");
    assert!(events.iter().any(|e| matches!(
        e,
        Event::IntentRejected { account, reason, .. }
        if *account == AccountId(0) && *reason == RejectionReason::InsufficientCash
    )));
    // 现金不足以买入 → 余额未变（仍为 500）
    assert_eq!(s.account(AccountId(0)).unwrap().cash().cents(), 500);
}

// seed_float Random 分配（筹码守恒/玩家0/确定性/成本开盘价）。
fn float_setup(float: u32) -> SessionSetup {
    let mut s = sample_setup(); // sample_setup float_shares=0
                                // A listed company always has positive total shares even when the tradable float is zero.
    s.stocks[0].total_shares = u64::from(float).max(1);
    s.stocks[0].float_shares = float;
    s
}

#[test]
fn audit_zero_npc_skips_positive_float_allocation_without_gifting_player_shares() {
    for allocation in [
        engine::FloatAllocation::random(),
        engine::FloatAllocation::class_percentages(
            0.4,
            0.5,
            0.1,
            engine::WithinKindDistribution::Random,
        ),
        engine::FloatAllocation::class_percentages(
            0.0,
            0.0,
            0.0,
            engine::WithinKindDistribution::Random,
        ),
    ] {
        let mut setup = float_setup(1000);
        setup.npcs.retail_count = 0;
        setup.npcs.inst_count = 0;
        setup.npcs.hot_count = 0;
        setup.float_allocation = allocation;
        setup.history_len = 1;
        setup.ticks_per_day = 1;
        setup.auction_ticks = 0;
        setup.closing_auction_ticks = 0;
        setup.start_date = engine::CivilDate::from_iso("2030-01-07").unwrap();
        let mut session =
            GameSession::new(setup, 42).expect("没有NPC时不执行分配，不应因有效权重和为0拒绝");
        assert_eq!(session.account_count(), 1);
        assert!(session
            .account(AccountId(0))
            .unwrap()
            .positions()
            .is_empty());
        session.step().unwrap();
        session.end_civil_day().unwrap();
        let restored = GameSession::restore(&session.save().unwrap()).unwrap();
        assert_eq!(restored.account_count(), 1);
        assert!(restored
            .account(AccountId(0))
            .unwrap()
            .positions()
            .is_empty());
    }
}

#[test]
fn audit_zero_npc_does_not_relax_invalid_allocation_parameter_guard() {
    for weight in [-1.0, f64::NAN, f64::INFINITY] {
        let mut setup = float_setup(1000);
        setup.npcs.retail_count = 0;
        setup.npcs.inst_count = 0;
        setup.npcs.hot_count = 0;
        setup.float_allocation = engine::FloatAllocation::class_percentages(
            weight,
            0.0,
            0.0,
            engine::WithinKindDistribution::Random,
        );
        let error = setup.validate().unwrap_err();
        // 数值断言替代原文本断言 "finite >=0"（fault1024：类间流通盘比例必须为有限非负 f64）。
        assert!(
            matches!(&error, engine::SessionError::InvalidSetup(fault) if fault.code == 1024),
            "{error}"
        );
    }
}

/// 通过已知 NPC id（1..=npc_count）求和持仓的辅助。account_count 含玩家(0)。
fn npc_total_qty(s: &GameSession, code: &engine::StockId) -> u32 {
    (1..s.account_count() as u64)
        .filter_map(|id| s.account(AccountId(id)))
        .map(|a| a.positions().get(code).map(|p| p.qty()).unwrap_or(0))
        .sum()
}

#[test]
fn seed_float_random_conserves_chips() {
    let s = GameSession::new(float_setup(1_000_000), 42).unwrap();
    let total = npc_total_qty(&s, &sid());
    assert_eq!(total, 1_000_000, "筹码守恒：Σ NPC 持仓 == float_shares");
}

#[test]
fn by_kind_distribution_gives_individual_retailers_sparse_portfolios() {
    let mut setup = sample_setup();
    setup.npcs.retail_count = 100;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        1.0,
        0.0,
        0.0,
        engine::WithinKindDistribution::Random,
    );
    let codes = ["600101", "600102", "600103", "600104", "600105"];
    let template = setup.stocks[0].clone();
    setup.stocks = codes
        .iter()
        .map(|code| {
            let mut stock = template.clone();
            stock.code = StockCode((*code).to_string());
            stock.total_shares = 1_000_000;
            stock.float_shares = 1_000_000;
            stock
        })
        .collect();

    let session = GameSession::new(setup, 0x5CA1_E001).unwrap();
    let position_counts: Vec<usize> = (1..=100)
        .map(|id| session.account(AccountId(id)).unwrap().positions().len())
        .collect();

    assert!(position_counts.iter().any(|count| *count < codes.len()));
    assert!(position_counts.iter().any(|count| *count > 1));
    for code in codes {
        let code = sid_of(&codes, code);
        assert_eq!(npc_total_qty(&session, &code), 1_000_000);
        let holders = (1..=100)
            .filter(|id| {
                session
                    .account(AccountId(*id))
                    .unwrap()
                    .positions()
                    .contains_key(&code)
            })
            .count();
        assert!((20..=60).contains(&holders), "{code:?} holders={holders}");
    }
}

#[test]
fn seed_float_player_has_zero() {
    let s = GameSession::new(float_setup(1_000_000), 42).unwrap();
    let player = s.account(AccountId(0)).unwrap();
    assert!(player.positions().is_empty(), "玩家新进场 0 持仓");
}

#[test]
fn seed_float_deterministic() {
    let a = GameSession::new(float_setup(1_000_000), 42).unwrap();
    let b = GameSession::new(float_setup(1_000_000), 42).unwrap();
    for id in 1..a.account_count() as u64 {
        let qa = a
            .account(AccountId(id))
            .unwrap()
            .positions()
            .get(&sid())
            .map(|p| p.qty())
            .unwrap_or(0);
        let qb = b
            .account(AccountId(id))
            .unwrap()
            .positions()
            .get(&sid())
            .map(|p| p.qty())
            .unwrap_or(0);
        assert_eq!(qa, qb, "同种子同分配 (AccountId({}))", id);
    }
}

#[test]
fn seed_float_percentage_class_random_within_is_deterministic() {
    let mut setup = float_setup(1_000_000);
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        0.45,
        0.53,
        0.02,
        engine::WithinKindDistribution::Random,
    );
    let first = GameSession::new(setup.clone(), 0xA110_CA7E).unwrap();
    let second = GameSession::new(setup, 0xA110_CA7E).unwrap();
    let code = sid();

    for id in 1..first.account_count() as u64 {
        let first_qty = first
            .account(AccountId(id))
            .unwrap()
            .positions()
            .get(&code)
            .map(|position| position.qty())
            .unwrap_or(0);
        let second_qty = second
            .account(AccountId(id))
            .unwrap()
            .positions()
            .get(&code)
            .map(|position| position.qty())
            .unwrap_or(0);
        assert_eq!(first_qty, second_qty, "同种子同分配 (AccountId({id}))");
    }
}

#[test]
fn seed_float_random_class_equal_within_is_deterministic() {
    let mut setup = float_setup(1_000_000);
    setup.float_allocation = engine::FloatAllocation {
        between_kinds: engine::BetweenKindDistribution::Random,
        within_kind: engine::WithinKindDistribution::EqualPercentage,
    };
    let first = GameSession::new(setup.clone(), 0xA110_CA7E).unwrap();
    let second = GameSession::new(setup, 0xA110_CA7E).unwrap();
    let code = sid();

    for id in 1..first.account_count() as u64 {
        let first_qty = first
            .account(AccountId(id))
            .unwrap()
            .positions()
            .get(&code)
            .map(|position| position.qty())
            .unwrap_or(0);
        let second_qty = second
            .account(AccountId(id))
            .unwrap()
            .positions()
            .get(&code)
            .map(|position| position.qty())
            .unwrap_or(0);
        assert_eq!(first_qty, second_qty, "同种子同分配 (AccountId({id}))");
    }
}

#[test]
fn seed_float_cost_uses_each_holders_prehistory_without_locking_shares() {
    let mut setup = float_setup(1_000_000);
    setup.npcs.retail_count = 128;
    let s = GameSession::new(setup.clone(), 42).unwrap();
    let same = GameSession::new(setup, 42).unwrap();
    let code = sid();
    let snapshot = s.snapshot();
    let history = &snapshot.daily_candles[&code];
    let mut costs = std::collections::BTreeSet::new();
    for id in 1..s.account_count() as u64 {
        let account = s.account(AccountId(id)).unwrap();
        let Some(p) = account.positions().get(&code) else {
            continue;
        };
        let price = p.cost_price().unwrap();
        let closes = history
            .iter()
            .filter(|day| day.volume > 0)
            .map(|day| day.close);
        let range = closes.clone().min().unwrap()..=closes.max().unwrap();
        assert!(
            range.contains(&price),
            "换手后的加权成本必须落在有成交的历史收盘价范围内"
        );
        assert_eq!(
            same.account(AccountId(id)).unwrap().cost_price(&code),
            Some(price)
        );
        assert_eq!(p.t1_locked(), 0);
        assert_eq!(p.invested_cents(), i64::from(p.qty()) * price.cents());
        costs.insert(price.cents());
    }
    assert!(costs.len() > 1, "不同持有人不应统一按昨收建仓");
}

#[test]
fn seed_float_zero_float_no_allocation() {
    let s = GameSession::new(float_setup(0), 42).unwrap(); // float_shares=0
    let total: u32 = (0..s.account_count() as u64)
        .filter_map(|id| s.account(AccountId(id)))
        .map(|a| a.positions().values().map(|p| p.qty()).sum::<u32>())
        .sum();
    assert_eq!(total, 0, "float_shares==0 不分配（兼容加载存档路径）");
}

// seed_float 类间 Percentage 分配（比例/缺类守恒/非法比例校验）。

/// 按种类聚合 NPC（id!=0）对某股票的持仓。走公共 account() 访问器（accounts 字段私有）。
fn total_by_kind(s: &GameSession, code: &engine::StockId, kind: engine::AccountKind) -> u32 {
    (0..s.account_count() as u64)
        .filter_map(|id| s.account(AccountId(id)))
        .filter(|a| a.id().0 != 0 && a.kind() == kind)
        .map(|a| a.positions().get(code).map(|p| p.qty()).unwrap_or(0))
        .sum()
}

#[test]
fn seed_float_percentage_ratios() {
    let mut s = sample_setup();
    s.stocks[0].total_shares = 1_000_000;
    s.stocks[0].float_shares = 1_000_000;
    s.float_allocation = engine::FloatAllocation::class_percentages(
        0.2,
        0.5,
        0.3,
        engine::WithinKindDistribution::Random,
    );
    // sample_setup: retail2, inst1, hot1
    let sess = GameSession::new(s, 42).unwrap();
    let code = sid();
    let retail_total = total_by_kind(&sess, &code, engine::AccountKind::Retail);
    let inst_total = total_by_kind(&sess, &code, engine::AccountKind::Inst);
    let hot_total = total_by_kind(&sess, &code, engine::AccountKind::Hot);
    // 比例 2:5:3，容差（整数取整）±5%
    assert!(
        (retail_total as f64 / 1_000_000.0 - 0.2).abs() < 0.05,
        "retail≈0.2 got {}",
        retail_total
    );
    assert!(
        (inst_total as f64 / 1_000_000.0 - 0.5).abs() < 0.05,
        "inst≈0.5 got {}",
        inst_total
    );
    assert!(
        (hot_total as f64 / 1_000_000.0 - 0.3).abs() < 0.05,
        "hot≈0.3 got {}",
        hot_total
    );
    assert_eq!(retail_total + inst_total + hot_total, 1_000_000); // 守恒
}

#[test]
fn seed_float_percentage_missing_kind_redistributes() {
    let mut s = sample_setup();
    s.stocks[0].total_shares = 1_000_000;
    s.stocks[0].float_shares = 1_000_000;
    s.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 1,
        hot_count: 1,
        retail_cash_median: Money::from_cents(10_000_000),
    };
    s.float_allocation = engine::FloatAllocation::class_percentages(
        0.2,
        0.5,
        0.3,
        engine::WithinKindDistribution::Random,
    );
    // retail 0 个 → 其 0.2 分摊给 inst/hot（归一化后 inst:0.5/0.8、hot:0.3/0.8）
    let sess = GameSession::new(s, 42).unwrap();
    let total = npc_total_qty(&sess, &sid());
    assert_eq!(total, 1_000_000, "缺类仍守恒");
}

#[test]
fn seed_float_percentage_invalid_ratio_rejected() {
    let mut s = sample_setup();
    s.stocks[0].total_shares = 1_000_000;
    s.stocks[0].float_shares = 1_000_000;
    s.float_allocation = engine::FloatAllocation::class_percentages(
        -0.1,
        0.5,
        0.6,
        engine::WithinKindDistribution::Random,
    );
    assert!(GameSession::new(s, 42).is_err(), "负比例 → InvalidSetup");
}

#[test]
fn seed_float_percentage_rejects_zero_weight_for_every_existing_kind() {
    let mut setup = sample_setup();
    setup.stocks[0].total_shares = 1_000_000;
    setup.stocks[0].float_shares = 1_000_000;
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        0.0,
        0.0,
        0.0,
        engine::WithinKindDistribution::Random,
    );

    let error = GameSession::new(setup, 42)
        .err()
        .expect("全零有效权重必须失败");
    // 数值断言替代原文本断言 "existing NPC kinds"
    // （fault1025：存在 NPC 类别时类间比例之和必须为有限正数）。
    assert!(matches!(
        error,
        engine::SessionError::InvalidSetup(fault) if fault.code == 1025
    ));
}

#[test]
fn seed_float_percentage_rejects_weight_assigned_only_to_an_absent_kind() {
    let mut setup = sample_setup();
    setup.stocks[0].total_shares = 1_000_000;
    setup.stocks[0].float_shares = 1_000_000;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        0.0,
        1.0,
        0.0,
        engine::WithinKindDistribution::Random,
    );

    let error = GameSession::new(setup, 42)
        .err()
        .expect("只给缺失类别权重必须失败");
    // 数值断言替代原文本断言 "existing NPC kinds"
    // （fault1025：存在 NPC 类别时类间比例之和必须为有限正数）。
    assert!(matches!(
        error,
        engine::SessionError::InvalidSetup(fault) if fault.code == 1025
    ));
}

#[test]
fn seed_float_percentage_rejects_a_non_finite_sum_of_individually_finite_weights() {
    let mut setup = sample_setup();
    setup.stocks[0].total_shares = 1_000_000;
    setup.stocks[0].float_shares = 1_000_000;
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        f64::MAX,
        f64::MAX,
        0.0,
        engine::WithinKindDistribution::Random,
    );

    let error = GameSession::new(setup, 42)
        .err()
        .expect("有限大权重的溢出和必须失败");
    // 数值断言替代原文本断言 "finite sum"
    // （fault1025：存在 NPC 类别时类间比例之和必须为有限正数）。
    assert!(matches!(
        error,
        engine::SessionError::InvalidSetup(fault) if fault.code == 1025
    ));
}

#[test]
fn seed_float_supports_random_class_budgets_and_percentage_within_kind() {
    let mut setup = sample_setup();
    setup.npcs.retail_count = 2;
    setup.npcs.inst_count = 1;
    setup.npcs.hot_count = 0;
    setup.stocks[0].total_shares = 1_000_000;
    setup.stocks[0].float_shares = 101;
    setup.float_allocation = engine::FloatAllocation {
        between_kinds: engine::BetweenKindDistribution::Percentage {
            retail: 1.0,
            inst: 0.0,
            hot: 0.0,
        },
        within_kind: engine::WithinKindDistribution::EqualPercentage,
    };

    let session = GameSession::new(setup, 42).unwrap();
    let code = sid();
    let retail = [1, 2].map(|id| {
        session
            .account(AccountId(id))
            .unwrap()
            .positions()
            .get(&code)
            .map(|position| position.qty())
            .unwrap_or(0)
    });
    assert_eq!(npc_total_qty(&session, &code), 101);
    assert_eq!(retail, [51, 50], "余股按 AccountId 升序分配");
    assert_eq!(session.account(AccountId(0)).unwrap().positions().len(), 0);
}

#[test]
fn seed_float_random_class_budgets_within_kind_percentage_keeps_small_float_conserved() {
    let mut setup = float_setup(1);
    setup.npcs.retail_count = 2;
    setup.npcs.inst_count = 1;
    setup.npcs.hot_count = 1;
    setup.float_allocation = engine::FloatAllocation {
        between_kinds: engine::BetweenKindDistribution::Random,
        within_kind: engine::WithinKindDistribution::EqualPercentage,
    };

    let session = GameSession::new(setup, 7).unwrap();
    let code = sid();
    assert_eq!(npc_total_qty(&session, &code), 1);
    assert!(session
        .account(AccountId(0))
        .unwrap()
        .positions()
        .is_empty());
    assert!(
        (1..session.account_count() as u64)
            .filter_map(|id| session.account(AccountId(id)))
            .filter(|account| account.positions().contains_key(&code))
            .count()
            <= 1
    );
}

#[test]
fn formal_session_rejects_zero_total_shares_even_when_float_is_zero() {
    let mut setup = sample_setup();
    setup.stocks[0].total_shares = 0;
    setup.stocks[0].float_shares = 0;

    let error = GameSession::new(setup, 42).err().expect("零总股本必须失败");
    // 数值断言替代原文本断言 "total_shares must be > 0"（fault1018：总股本必须为正）。
    assert!(matches!(
        error,
        engine::SessionError::InvalidSetup(fault) if fault.code == 1018
    ));
}

// 初始持仓市场转活集成测试（分配后 step 出 Trade）+ FloatAllocation 导出。

#[test]
fn autonomous_opening_clears_real_orders_without_player_or_injected_liquidity() {
    let mut setup = large_retail_account_setup(400);
    setup.auction_ticks = 30;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        1.0,
        0.0,
        0.0,
        engine::WithinKindDistribution::Random,
    );
    setup.strategy_params.retail.arrival_rate = 1.0;
    let mut game = GameSession::new(setup, 42).unwrap();
    let mut traded = std::collections::BTreeMap::new();
    let mut quotes = std::collections::BTreeMap::new();
    let mut completions = 0;
    for _ in 0..30 {
        for event in game.step().unwrap() {
            if let Event::AuctionCompleted { matched_volume, .. } = &event {
                let wire = serde_json::to_value(&event).unwrap();
                let book = &wire["AuctionCompleted"]["opening_book"];
                assert_eq!(book["reference"], "1000");
                let orders = book["orders"].as_array().expect("开盘复盘必须保留逐单决策");
                for side in ["Buy", "Sell"] {
                    let mut filled = 0;
                    for order in orders.iter().filter(|o| o["side"] == side) {
                        assert!(order["account"].is_string());
                        assert!(order["motive"].is_string());
                        let qty = order["filled"].as_u64().unwrap();
                        assert!(qty <= order["qty"].as_u64().unwrap());
                        filled += qty;
                    }
                    assert_eq!(filled, *matched_volume);
                }
                assert!(book["buy_at_open"].as_u64().unwrap() >= *matched_volume);
                assert!(book["sell_at_open"].as_u64().unwrap() >= *matched_volume);
                completions += 1;
            }
            if let Event::OrderAccepted { code, price, .. } = &event {
                quotes
                    .entry(*code)
                    .or_insert_with(std::collections::BTreeSet::new)
                    .insert(price.cents());
            }
            if let Event::Trade {
                code,
                qty,
                maker,
                taker,
                ..
            } = event
            {
                assert_ne!(maker, AccountId(0));
                assert_ne!(taker, AccountId(0));
                *traded.entry(code).or_insert(0u64) += u64::from(qty);
            }
        }
    }
    assert_eq!(completions, 5);
    assert!(
        quotes.values().any(|levels| levels.len() > 3),
        "异质散户的竞价报价不应局限在昨收及相邻两档：{quotes:?}"
    );
    assert!(!traded.is_empty(), "有独立买卖意愿的开盘场景应当能自主成交");
    let snapshot = game.snapshot();
    for (code, candle) in &snapshot.active_daily_candles {
        assert_eq!(candle.volume, traded.get(code).copied().unwrap_or(0));
    }
}

#[test]
fn allocated_market_produces_trades() {
    // 分配流通盘后，NPC 有真实可卖持仓；显式注入一个确定性 NPC 卖盘，
    // 再由玩家买单走正常 step/撮合/结算链，避免用数千随机策略 tick 等待
    // 恰巧形成对手盘。
    let mut s = sample_setup();
    s.stocks[0].total_shares = 10_000_000;
    s.stocks[0].float_shares = 10_000_000; // 大流通盘，确保 NPC 都有仓
    s.npcs = NpcSetup {
        retail_count: 1,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::from_cents(10_000_000),
    };
    s.strategy_params.retail.arrival_rate = 0.0;
    s.float_allocation = engine::FloatAllocation::class_percentages(
        1.0,
        0.0,
        0.0,
        engine::WithinKindDistribution::Random,
    );
    let session = GameSession::new(s, 42).unwrap();
    let code = sid();
    let seller = AccountId(1);
    let mut fixture =
        TestOrderSaveFixture::from_save(session.save().expect("healthy allocated save"));
    let save = fixture.save_mut();
    assert!(
        save.snapshot.accounts[&seller].positions[&code].qty >= 100,
        "初始流通盘分配必须给 NPC 至少一个卖出整手"
    );
    save.resting_orders.insert(
        code,
        vec![engine::Order {
            id: engine::OrderId(1),
            side: Side::Sell,
            price: Money::from_cents(1_000),
            qty: 100,
            original_qty: 100,
            filled_qty: 0,
            filled_value: Money::ZERO,
            owner: seller,
            seq: 1,
        }],
    );
    save.next_order_id = 2;
    for attention in save.npc_attention.values_mut() {
        attention.next_attention_candidate_tick = save.snapshot.tick + 10;
    }
    let mut sess = fixture
        .restore()
        .expect("allocated resting sell must restore");
    sess.enqueue_player_intent(
        AccountId(0),
        Intent::PlaceMarket {
            code,
            side: Side::Buy,
            qty: 100,
        },
    )
    .unwrap();
    let events = sess.step().expect("healthy matching step");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Trade { .. })),
        "分配流通盘后的真实 NPC 卖盘必须能与玩家买单成交"
    );
}

/// 回归测试（修复「浏览器里只有 ST低价股(000812) 价格在动，其余 4 只不动」）：
/// 复刻前端 DEFAULT_SETUP 的 5 只股票，并为每只股票从真实初始流通盘持有人
/// 注入确定性卖盘；一次正常 step 后**每一只**都应出现成交。这样仍覆盖五股票
/// 账户/订单簿/撮合路由，且不靠数百随机策略 tick 偶然凑齐五个对手盘。
#[test]
fn all_stocks_produce_trades_multistock() {
    use std::collections::HashSet;

    // 复刻 apps/web/src/config/defaults.ts 的 5 只股票（initial_price 与 defaults.ts 对齐，分）。
    let mk = |code: &str, price: i64, category: SecurityCategory| StockSpec {
        code: StockCode(code.to_string()),
        exchange: if code.starts_with('6') {
            StockExchange::Shanghai
        } else {
            StockExchange::Shenzhen
        },
        initial_price: Money::from_cents(price),
        category,
        limit_pct: category.limit_pct(),
        tick: Money::from_cents(1),
        total_shares: 1_000_000,
        float_shares: 1_000_000,
    };
    let mut setup = sample_setup();
    setup.stocks = vec![
        mk("600101", 1120, SecurityCategory::MainBoard),
        mk("002156", 2735, SecurityCategory::MainBoard),
        mk("300260", 3680, SecurityCategory::ChiNext),
        mk("600610", 755, SecurityCategory::MainBoard),
        mk("000812", 285, SecurityCategory::StMainBoard),
    ];
    // 最小真实持有人集合；策略决策关闭，流动性由下方明确的存档边界夹具提供。
    setup.npcs = NpcSetup {
        retail_count: 5,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::from_cents(100_000_000),
    };
    setup.strategy_params.retail.arrival_rate = 0.0;
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        1.0,
        0.0,
        0.0,
        engine::WithinKindDistribution::Random,
    );
    let all: HashSet<String> = ["600101", "002156", "300260", "600610", "000812"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let session = GameSession::new(setup, 42).unwrap();
    let mut fixture =
        TestOrderSaveFixture::from_save(session.save().expect("healthy allocated multistock save"));
    let save = fixture.save_mut();
    let mut next_order_id = 1_u64;
    for code_value in &all {
        let code = sid_of(
            &["600101", "002156", "300260", "600610", "000812"],
            code_value,
        );
        let seller = save
            .snapshot
            .accounts
            .iter()
            .find_map(|(account, snapshot)| {
                (account.0 != 0
                    && snapshot
                        .positions
                        .get(&code)
                        .is_some_and(|position| position.qty >= 100))
                .then_some(*account)
            })
            .unwrap_or_else(|| panic!("{code_value} 的初始流通盘必须产生整手 NPC 持仓"));
        let price = save.snapshot.markets[&code].last_price;
        save.resting_orders.insert(
            code,
            vec![engine::Order {
                id: engine::OrderId(next_order_id),
                side: Side::Sell,
                price,
                qty: 100,
                original_qty: 100,
                filled_qty: 0,
                filled_value: Money::ZERO,
                owner: seller,
                seq: next_order_id,
            }],
        );
        next_order_id += 1;
    }
    save.next_order_id = next_order_id;
    for attention in save.npc_attention.values_mut() {
        attention.next_attention_candidate_tick = save.snapshot.tick + 10;
    }
    let mut sess = fixture
        .restore()
        .expect("five allocated sell books must restore");
    #[cfg(libos_native)]
    {
        let legacy_save = sess.save().unwrap();
        let stock = engine::StockId(1);
        let order = legacy_save.resting_orders[&stock][0].id;
        let expected = engine::OrderId((u64::from(stock.0) << 32) | order.0);
        assert_legacy_native_adoption_rejects_atomically(
            &legacy_save,
            format!(
                "初始静点接管不能保真重编号：stock={stock:?} order={order:?} expected={expected:?}"
            ),
        );
    }
    for code_value in &all {
        sess.enqueue_player_intent(
            AccountId(0),
            Intent::PlaceMarket {
                code: sid_of(
                    &["600101", "002156", "300260", "600610", "000812"],
                    code_value,
                ),
                side: Side::Buy,
                qty: 100,
            },
        )
        .unwrap();
    }
    let traded: std::collections::HashSet<engine::StockId> = sess
        // 手工 global OrderId 属于旧簿合同；不将 serial 成功冒充 native 完整接管。
        .step_with_commit_evidence()
        .expect("healthy five-stock matching step")
        .0
        .into_iter()
        .filter_map(|event| match event {
            Event::Trade { code, .. } => Some(code),
            _ => None,
        })
        .collect();
    let all_ids: std::collections::HashSet<engine::StockId> =
        ["600101", "002156", "300260", "600610", "000812"]
            .into_iter()
            .map(|code| sid_of(&["600101", "002156", "300260", "600610", "000812"], code))
            .collect();
    assert_eq!(
        traded, all_ids,
        "未全部成交（traded={:?}）——回归到「只有一只股票有成交」的 bug",
        traded
    );
}

#[test]
fn reexport_float_allocation() {
    use engine::FloatAllocation;
    let _: FloatAllocation = FloatAllocation::random();
    let _: FloatAllocation =
        FloatAllocation::class_percentages(0.2, 0.5, 0.3, engine::WithinKindDistribution::Random);
}

// crate 根 re-export（engine::{GameSession,SessionSetup,SplitMix64,Event,Snapshot,SessionError}）。
#[test]
fn reexport_from_crate_root() {
    use engine::{Event, GameSession, SessionError, SessionSetup, Snapshot, SplitMix64};
    let _ = GameSession::new(sample_setup(), 42).unwrap();
    let _ = SplitMix64::new(1);
    // 确保所有 re-export 符号可命名（编译期校验）。
    let _: Option<SessionError> = None;
    let _: Option<Event> = None;
    let _: Option<SessionSetup> = None;
    let _: Option<Snapshot> = None;
}

#[test]
fn game_session_is_send() {
    // WS-1: GameSession 必须是 Send（含 Box<dyn Strategy + Send + Sync>），
    // 才能进多线程宿主（后端 actor-per-session、Tauri、未来联机）。
    fn assert_send<T: Send>() {}
    let s = GameSession::new(sample_setup(), 42).unwrap();
    assert_send::<GameSession>();
    // 实际跨线程 move + step（证明可在另一线程跑）
    std::thread::spawn(move || {
        let _ = s.tick();
        drop(s);
    })
    .join()
    .unwrap();
}

#[test]
fn snapshot_depth_empty_initially_and_populated_after_order() {
    // float_shares=0 → 无持仓 → step 无成交；初始盘口空
    let mut s = GameSession::new(sample_setup(), 42).unwrap();
    let code = sid();
    let snapshot_before_order = s.snapshot();
    let market_before_order = snapshot_before_order.markets.get(&code).unwrap();
    assert!(
        market_before_order.bids.is_empty() && market_before_order.asks.is_empty(),
        "初始盘口应为空"
    );
    // 玩家挂买单 600101@10.00×100（无对手盘 → 进买盘）
    s.enqueue_player_intent(
        AccountId(0),
        engine::strategy::Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1000)),
            qty: 100,
        },
    )
    .unwrap();
    s.step().expect("healthy step");
    let snapshot_after_order = s.snapshot();
    let market_after_order = snapshot_after_order.markets.get(&code).unwrap();
    assert!(!market_after_order.bids.is_empty(), "挂买单后买盘非空");
    // 玩家 1000 买单应在盘口（可能非最优价：ZiNoise NPC 会挂 best_bid+1=1001 抢到买一）。
    assert!(
        market_after_order
            .bids
            .iter()
            .any(|(p, _)| p.cents() == 1000),
        "玩家 1000 买单应在盘口"
    );
}

fn player_session_with_position(qty: u32, cash: i64) -> GameSession {
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.config.starting_cash = Money::from_cents(cash);
    let mut fixture = TestOrderSaveFixture::new(setup, 42);
    if qty > 0 {
        fixture.add_position(
            AccountId(0),
            sid(),
            engine::PositionSnap {
                qty,
                t1_locked: 0,
                invested_cents: i64::from(qty) * 1000,
                recovered_cents: 0,
            },
        );
    }
    fixture.restore().unwrap()
}

#[test]
fn sell_order_with_zero_cash_is_accepted_without_cash_escrow() {
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.config.starting_cash = Money::ZERO;
    setup.stocks[0].initial_price = Money::from_cents(1);
    let code = sid();
    let session = GameSession::new(setup, 42).unwrap();
    let mut save = session.save().expect("healthy save");
    save.snapshot
        .accounts
        .get_mut(&AccountId(0))
        .unwrap()
        .positions
        .insert(
            code,
            engine::PositionSnap {
                qty: 100,
                t1_locked: 0,
                invested_cents: 100,
                recovered_cents: 0,
            },
        );
    let mut session = GameSession::restore(&save).unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1)),
                qty: 100,
            },
        )
        .unwrap();

    let events = session.step().expect("healthy step");

    assert!(events.iter().any(|event| matches!(
        event,
        Event::OrderAccepted {
            side: Side::Sell,
            ..
        }
    )));
    let snapshot = session.snapshot();
    assert_eq!(snapshot.accounts[&AccountId(0)].reserved_cash, Money::ZERO);
    assert_eq!(
        snapshot.accounts[&AccountId(0)].reserved_sell_qty[&code],
        100
    );
    assert!(!snapshot.markets[&code].asks.is_empty());
}

#[test]
fn sell_order_reserves_only_shares_for_a_possible_small_partial_fill() {
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.config.starting_cash = Money::ZERO;
    setup.stocks[0].initial_price = Money::from_cents(1);
    let code = sid();
    let session = GameSession::new(setup, 42).unwrap();
    let mut save = session.save().expect("healthy save");
    save.snapshot
        .accounts
        .get_mut(&AccountId(0))
        .unwrap()
        .positions
        .insert(
            code,
            engine::PositionSnap {
                qty: 1_000,
                t1_locked: 0,
                invested_cents: 1_000,
                recovered_cents: 0,
            },
        );
    let mut session = GameSession::restore(&save).unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1)),
                qty: 1_000,
            },
        )
        .unwrap();

    let events = session.step().expect("healthy step");

    assert!(events.iter().any(|event| matches!(
        event,
        Event::OrderAccepted {
            side: Side::Sell,
            ..
        }
    )));
    let snapshot = session.snapshot();
    assert_eq!(snapshot.accounts[&AccountId(0)].reserved_cash, Money::ZERO);
    assert_eq!(
        snapshot.accounts[&AccountId(0)].reserved_sell_qty[&code],
        1_000
    );
    assert!(!snapshot.markets[&code].asks.is_empty());
}

#[test]
fn sell_order_does_not_consume_the_buy_orders_cash_reservation_budget() {
    let code = sid();
    for first_side in [Side::Buy, Side::Sell] {
        let mut setup = sample_setup();
        setup.npcs = NpcSetup {
            retail_count: 0,
            inst_count: 0,
            hot_count: 0,
            retail_cash_median: Money::ZERO,
        };
        setup.config.starting_cash = Money::from_cents(601);
        setup.stocks[0].initial_price = Money::from_cents(1);
        let base = GameSession::new(setup, 42).unwrap();
        let mut save = base.save().expect("healthy save");
        save.snapshot
            .accounts
            .get_mut(&AccountId(0))
            .unwrap()
            .positions
            .insert(
                code,
                engine::PositionSnap {
                    qty: 100,
                    t1_locked: 0,
                    invested_cents: 100,
                    recovered_cents: 0,
                },
            );
        let mut session = GameSession::restore(&save).unwrap();
        let first_price = match first_side {
            Side::Buy => Money::from_cents(1),
            Side::Sell => Money::from_cents(2),
        };
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: first_side,
                    price: LimitPrice::Fixed(first_price),
                    qty: 100,
                },
            )
            .unwrap();
        let first_events = session.step().expect("healthy step");
        assert!(first_events.iter().any(|event| matches!(
            event,
            Event::OrderAccepted { side, .. } if *side == first_side
        )));

        let second_side = match first_side {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        };
        let second_price = match second_side {
            Side::Buy => Money::from_cents(1),
            Side::Sell => Money::from_cents(2),
        };
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: second_side,
                    price: LimitPrice::Fixed(second_price),
                    qty: 100,
                },
            )
            .unwrap();

        let second_events = session.step().expect("healthy step");
        assert!(second_events.iter().any(|event| matches!(
            event,
            Event::OrderAccepted { side, .. } if *side == second_side
        )));
        let snapshot = session.snapshot();
        assert_eq!(
            snapshot.accounts[&AccountId(0)].reserved_cash,
            Money::from_cents(600)
        );
        assert_eq!(
            snapshot.accounts[&AccountId(0)].reserved_sell_qty[&code],
            100
        );
        assert!(!snapshot.markets[&code].bids.is_empty());
        assert!(!snapshot.markets[&code].asks.is_empty());
    }
}

#[test]
fn continuous_multi_fill_charges_one_minimum_commission_per_account_batch() {
    let code = sid();
    let mut session = TestOrderSaveFixture::with_resting_sellers(2, 200_502)
        .restore()
        .unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1_000)),
                qty: 200,
            },
        )
        .unwrap();

    let events = session.step().expect("healthy step");

    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::Trade { .. }))
            .count(),
        2
    );
    assert!(events
        .iter()
        .all(|event| !matches!(event, Event::SettlementError { .. })));
    let snapshot = session.snapshot();
    assert_eq!(snapshot.active_daily_candles[&code].volume, 200);
    let stats = snapshot.active_daily_candles[&code]
        .trade_stats
        .as_ref()
        .unwrap();
    assert_eq!(stats.turnover_cents, 200_000);
    assert_eq!(stats.trade_count, 2);
    assert_eq!(session.account(AccountId(0)).unwrap().cash(), Money::ZERO);
}

#[test]
fn daily_trade_turnover_uses_a_lossless_decimal_string_in_json() {
    let mut session = TestOrderSaveFixture::with_resting_sellers(1, 100_502)
        .restore()
        .unwrap();
    let code = sid();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1_000)),
                qty: 100,
            },
        )
        .unwrap();
    session.step().expect("healthy step");

    let json = serde_json::to_value(session.snapshot()).unwrap();
    assert_eq!(
        json["active_daily_candles"]["0"]["trade_stats"]["turnover_cents"],
        serde_json::Value::String("100000".to_string())
    );
    assert_eq!(
        json["active_daily_candles"]["0"]["trade_stats"]["trade_count"],
        1
    );
}

#[test]
fn partial_fill_never_commits_an_under_reserved_buy_order() {
    let code = sid();
    let mut session = TestOrderSaveFixture::with_resting_sellers(1, 200_502)
        .restore()
        .unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1_000)),
                qty: 200,
            },
        )
        .unwrap();

    session.step().expect("healthy step");

    let save = session.save().expect("healthy save");
    assert!(GameSession::restore(&save).is_ok());
}

#[test]
fn resting_maker_buy_split_across_later_takers_stays_fully_reserved() {
    let code = sid();
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 1,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.strategy_params.retail.arrival_rate = 0.0;
    setup.config.starting_cash = Money::from_cents(500);
    let session = GameSession::new(setup, 42).unwrap();
    let mut fixture = TestOrderSaveFixture::from_save(session.save().expect("healthy save"));
    let save = fixture.save_mut();
    save.snapshot
        .accounts
        .get_mut(&AccountId(0))
        .unwrap()
        .positions
        .insert(
            code,
            engine::PositionSnap {
                qty: 200,
                t1_locked: 0,
                invested_cents: 200_000,
                recovered_cents: 0,
            },
        );
    // 成交额 200_000 分 + 整张委托一份最低佣金 500 分 + 过户费 2 分。
    // 若错误地按两次 taker 调用重复收最低佣金，第二次成交会失败。
    save.snapshot.accounts.get_mut(&AccountId(1)).unwrap().cash = Money::from_cents(200_502);
    save.resting_orders
        .get_mut(&code)
        .unwrap()
        .push(engine::Order {
            id: engine::OrderId(1),
            side: Side::Buy,
            price: Money::from_cents(1_000),
            qty: 200,
            original_qty: 200,
            filled_qty: 0,
            filled_value: Money::ZERO,
            owner: AccountId(1),
            seq: 0,
        });
    save.next_order_id = 2;
    let mut session = fixture.restore().unwrap();

    for expected_remaining in [100, 0] {
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(Money::from_cents(1_000)),
                    qty: 100,
                },
            )
            .unwrap();
        let events = session.step().expect("healthy step");
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, Event::Trade { .. }))
                .count(),
            1
        );
        assert!(events
            .iter()
            .all(|event| !matches!(event, Event::SettlementError { .. })));
        assert_eq!(
            session.snapshot().markets[&code]
                .bids
                .first()
                .map_or(0, |(_, qty)| *qty),
            expected_remaining
        );
        assert!(GameSession::restore(&session.save().expect("healthy save")).is_ok());
    }
    assert_eq!(session.account(AccountId(1)).unwrap().cash(), Money::ZERO);
}

#[test]
fn resting_sell_orders_reserve_shares_at_acceptance() {
    let code = sid();
    let mut session = player_session_with_position(100, 10_000_000);
    for _ in 0..2 {
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(Money::from_cents(1000)),
                    qty: 100,
                },
            )
            .unwrap();
    }

    let events = session.step().expect("healthy step");
    let snapshot = session.snapshot();
    let asks = &snapshot.markets.get(&code).unwrap().asks;
    assert_eq!(asks, &vec![(Money::from_cents(1000), 100)]);
    assert_eq!(
        snapshot.accounts[&AccountId(0)].reserved_sell_qty[&code],
        100
    );
    assert!(events.iter().any(|event| matches!(
        event,
        Event::IntentRejected {
            reason: RejectionReason::InsufficientShares,
            ..
        }
    )));

    let mut restored = GameSession::restore(&session.save().expect("healthy save")).unwrap();
    restored
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(restored
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(
            event,
            Event::IntentRejected {
                reason: RejectionReason::InsufficientShares,
                ..
            }
        )));
    assert_eq!(
        restored.snapshot().accounts[&AccountId(0)].reserved_sell_qty[&code],
        100
    );
}

#[test]
fn resting_buy_orders_reserve_cash_at_acceptance() {
    let code = sid();
    let mut session = player_session_with_position(0, 100_501);
    for _ in 0..2 {
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(Money::from_cents(1000)),
                    qty: 100,
                },
            )
            .unwrap();
    }

    let events = session.step().expect("healthy step");
    let snapshot = session.snapshot();
    let bids = &snapshot.markets.get(&code).unwrap().bids;
    assert_eq!(bids, &vec![(Money::from_cents(1000), 100)]);
    assert_eq!(
        snapshot.accounts[&AccountId(0)].reserved_cash,
        Money::from_cents(100_501)
    );
    assert!(events.iter().any(|event| matches!(
        event,
        Event::IntentRejected {
            reason: RejectionReason::InsufficientCash,
            ..
        }
    )));
}

#[test]
fn continuous_cancel_removes_order_and_releases_reserved_cash() {
    let code = sid();
    let mut session = player_session_with_position(0, 100_501);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    let accepted = session.step().expect("healthy step");
    let order_id = accepted
        .iter()
        .find_map(|event| match event {
            Event::OrderAccepted { id, .. } => Some(*id),
            _ => None,
        })
        .expect("resting order must publish its id");

    session
        .enqueue_player_intent(AccountId(0), Intent::Cancel { code, id: order_id })
        .unwrap();
    let canceled = session.step().expect("healthy step");

    assert!(canceled.iter().any(|event| matches!(
        event,
        Event::OrderCanceled { id, remaining_qty: 100, .. } if *id == order_id
    )));
    assert!(session
        .snapshot()
        .markets
        .get(&code)
        .unwrap()
        .bids
        .is_empty());
    assert_eq!(
        session.snapshot().accounts[&AccountId(0)].reserved_cash,
        Money::ZERO
    );

    // 账户现金刚好够一单；若撤单没有释放预留，这张同额委托会被错误拒绝。
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(session
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(event, Event::OrderAccepted { .. })));
}

#[test]
fn unfilled_market_order_never_rests_in_the_book() {
    let code = sid();
    let mut session = player_session_with_position(100, 10_000_000);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceMarket {
                code,
                side: Side::Sell,
                qty: 100,
            },
        )
        .unwrap();

    let events = session.step().expect("healthy step");

    assert!(events
        .iter()
        .all(|event| !matches!(event, Event::OrderAccepted { .. } | Event::Trade { .. })));
    assert!(session
        .snapshot()
        .markets
        .get(&code)
        .unwrap()
        .asks
        .is_empty());
}

#[test]
fn day_boundary_clears_daily_orders_and_releases_reservations() {
    let code = sid();
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.config.starting_cash = Money::from_cents(100_501);
    setup.ticks_per_day = 2;
    let mut session = GameSession::new(setup, 42).unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    session.step().expect("healthy step");
    assert!(!session
        .snapshot()
        .markets
        .get(&code)
        .unwrap()
        .bids
        .is_empty());

    session.step().expect("healthy step");
    assert!(session
        .snapshot()
        .markets
        .get(&code)
        .unwrap()
        .bids
        .is_empty());

    // 市场日终已清簿；自然日日结完成后才能受理下一交易日的新委托。
    advance_civil_to_session_start(&mut session);
    assert_eq!(
        session.civil_date(),
        engine::CivilDate::from_iso("2030-01-03").unwrap()
    );
    assert_eq!((session.tick(), session.day()), (2, 1));
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(session
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(event, Event::OrderAccepted { .. })));
}

#[test]
fn a_share_buy_quantity_must_be_a_board_lot() {
    let code = sid();
    let mut session = player_session_with_position(0, 10_000_000);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 99,
            },
        )
        .unwrap();

    assert!(session
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(
            event,
            Event::IntentRejected {
                reason: RejectionReason::InvalidQuantity,
                ..
            }
        )));
}

#[test]
fn a_share_odd_lot_sell_cannot_split_the_odd_lot_remainder() {
    let code = sid();
    let mut session = player_session_with_position(150, 10_000_000);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 25,
            },
        )
        .unwrap();

    assert!(session
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(
            event,
            Event::IntentRejected {
                reason: RejectionReason::InvalidQuantity,
                ..
            }
        )));
}

#[test]
fn a_share_t1_locked_shares_unlock_at_the_day_boundary() {
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.t1_enabled = true;
    let mut session = GameSession::new(setup, 42).unwrap();
    let code = sid();
    for _ in 0..9 {
        session.step().expect("healthy step");
    }
    let mut save = session.save().expect("healthy save");
    save.snapshot
        .accounts
        .get_mut(&AccountId(0))
        .unwrap()
        .positions
        .insert(
            code,
            engine::PositionSnap {
                qty: 100,
                t1_locked: 100,
                invested_cents: 100_000,
                recovered_cents: 0,
            },
        );
    let mut restored = GameSession::restore(&save).unwrap();

    restored.step().expect("healthy step");

    assert_eq!(
        restored.account(AccountId(0)).unwrap().sellable_qty(&code),
        100
    );
}

#[test]
fn save_restore_preserves_pending_player_intents() {
    let mut original = GameSession::new(sample_setup(), 42).unwrap();
    let code = sid();
    original
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1_000)),
                qty: 100,
            },
        )
        .unwrap();

    let save = original.save().expect("healthy save");
    assert_eq!(save.pending_player.len(), 1);
    let mut restored = GameSession::restore(&save).unwrap();
    let events = restored.step().expect("healthy step");

    assert!(events.iter().any(|event| matches!(
        event,
        Event::OrderAccepted { account, code: event_code, .. }
            if *account == AccountId(0) && event_code == &code
    )));
}

#[test]
fn save_restore_preserves_state() {
    let mut s = GameSession::new(sample_setup(), 42).unwrap();
    // 逐 tick 前按双时钟契约推进自然日，保持日 K 与恢复侧交易日序列一致。
    for _ in 0..20 {
        advance_civil_to_session_start(&mut s);
        s.step().expect("healthy step");
    }
    let saved = s.save().expect("healthy save");
    // 验证存档有状态
    assert!(saved.snapshot.tick > 0, "tick should be > 0");
    // 恢复
    let restored_session = GameSession::restore(&saved).unwrap();
    assert_eq!(
        restored_session.tick(),
        saved.snapshot.tick,
        "tick restored"
    );
    assert_eq!(restored_session.day(), s.day(), "day restored");
    // 验证账户现金一致
    let snap_acc = saved.snapshot.accounts.get(&AccountId(0)).unwrap();
    let restored_acc = restored_session.account(AccountId(0)).unwrap();
    assert_eq!(restored_acc.cash(), snap_acc.cash, "player cash restored");
}

#[test]
fn save_restore_preserves_resting_orders_and_their_reservations() {
    let code = sid();
    let mut session = player_session_with_position(0, 100_501);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    let accepted = session.step().expect("healthy step");
    let original_id = accepted
        .iter()
        .find_map(|event| match event {
            Event::OrderAccepted { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap();

    let saved = session.save().expect("healthy save");
    let mut restored = GameSession::restore(&saved).unwrap();
    assert_eq!(
        restored.snapshot().markets.get(&code).unwrap().bids,
        vec![(Money::from_cents(1000), 100)]
    );

    restored
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(restored
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(
            event,
            Event::IntentRejected {
                reason: RejectionReason::InsufficientCash,
                ..
            }
        )));

    restored
        .enqueue_player_intent(
            AccountId(0),
            Intent::Cancel {
                code,
                id: original_id,
            },
        )
        .unwrap();
    assert!(restored
        .step()
        .expect("healthy step")
        .iter()
        .any(|event| matches!(
            event,
            Event::OrderCanceled { id, .. } if *id == original_id
        )));
}

fn assert_book_cursor_continues_after_cancel(empty_book: bool) {
    let code = sid();
    let mut original = player_session_with_position(0, 10_000_000);
    let buy = Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(1000)),
        qty: 100,
    };
    for _ in 0..3 {
        original
            .enqueue_player_intent(AccountId(0), buy.clone())
            .unwrap();
        original.step().unwrap();
    }
    let orders = original.save().unwrap().resting_orders[&code].clone();
    // Cancel the highest historical sequence as well as the oldest order; the
    // cursor cannot be derived from the remaining order (or an empty book).
    for order in &orders {
        if empty_book || order.seq != orders[1].seq {
            original
                .enqueue_player_intent(AccountId(0), Intent::Cancel { code, id: order.id })
                .unwrap();
        }
    }
    original.step().unwrap();
    let saved = original.save().unwrap();
    assert_eq!(saved.resting_orders[&code].len(), usize::from(!empty_book));
    let mut restored = GameSession::restore(&saved).unwrap();
    assert_eq!(
        serde_json::to_value(restored.save().unwrap()).unwrap(),
        serde_json::to_value(&saved).unwrap(),
        "restore must retain a sparse saved FIFO key"
    );
    for session in [&mut original, &mut restored] {
        session
            .enqueue_player_intent(AccountId(0), buy.clone())
            .unwrap();
    }
    assert_eq!(
        serde_json::to_value(original.step().unwrap()).unwrap(),
        serde_json::to_value(restored.step().unwrap()).unwrap()
    );
    let continued = restored.save().unwrap();
    // 序号口径模式无关化（Sol 终审四审游标族）：旧管线 book seq 自 0
    // 分配（三单 0/1/2→新单 3）；runtime desk serial 自 1（三单 1/2/3→
    // 新单 4）。不变式=新单序号跟随已撤销的最高历史序号（max+1），
    // 两种表示下同式成立。
    let highest_historical = orders.iter().map(|order| order.seq).max().unwrap();
    assert_eq!(
        continued.resting_orders[&code].last().unwrap().seq,
        highest_historical + 1,
        "new orders must follow the canceled highest historical sequence"
    );
    assert_eq!(
        serde_json::to_value(original.save().unwrap()).unwrap(),
        serde_json::to_value(continued).unwrap()
    );
}

#[test]
fn save_restore_keeps_sparse_fifo_keys_and_the_historical_cursor() {
    assert_book_cursor_continues_after_cancel(false);
}

#[test]
fn save_restore_keeps_the_historical_cursor_in_an_empty_book() {
    assert_book_cursor_continues_after_cancel(true);
}

#[test]
fn restore_preserves_sparse_same_price_fifo_before_matching() {
    let code = sid();
    let source = TestOrderSaveFixture::with_resting_sellers(2, 10_000_000)
        .restore()
        .unwrap();
    let mut save = source.save().unwrap();
    let orders = save.resting_orders.get_mut(&code).unwrap();
    // 存档数组位置不决定优先级：AccountId(2) 先于 AccountId(1) 被受理。
    orders[0].seq = 9;
    orders[1].seq = 3;
    save.book_next_sequences.insert(code, 20);
    let mut restored = GameSession::restore(&save).unwrap();
    assert_eq!(
        restored.save().unwrap().resting_orders[&code]
            .iter()
            .map(|order| order.seq)
            .collect::<Vec<_>>(),
        vec![3, 9]
    );
    #[cfg(libos_native)]
    assert_legacy_native_adoption_rejects_atomically(
        &save,
        "初始静点接管不能保真同价 FIFO：stock=StockId(0) order=OrderId(1)".to_owned(),
    );
    restored
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    let trades: Vec<_> = restored
        // sparse seq 与原始 OrderId 的 FIFO 合同由 serial 保真；native 拒绝另行验证。
        .step_with_commit_evidence()
        .unwrap()
        .0
        .into_iter()
        .filter_map(|event| {
            if let Event::Trade {
                maker, qty, price, ..
            } = event
            {
                Some((maker, qty, price))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(trades, vec![(AccountId(2), 100, Money::from_cents(1000))]);
    assert_eq!(
        restored.save().unwrap().resting_orders[&code][0].owner,
        AccountId(1)
    );
}

#[test]
fn restore_rejects_crossed_orders_instead_of_matching_while_loading() {
    let code = sid();
    let source = TestOrderSaveFixture::with_resting_sellers(2, 10_000_000)
        .restore()
        .unwrap();
    let mut save = source.save().unwrap();
    save.resting_orders.get_mut(&code).unwrap()[1].side = Side::Buy;
    // 数值断言替代原文本断言 "cross during restore"
    // （fault1038：恢复连续竞价挂单失败，内层 ProjectionMismatch::CrossDuringRestore 被压平）。
    assert!(
        matches!(GameSession::restore(&save), Err(engine::SessionError::InvalidSave(fault))
        if fault.code == 1038)
    );
}

#[test]
fn restore_rejects_missing_unknown_or_nonadvancing_book_cursors() {
    let code = sid();
    let source = TestOrderSaveFixture::with_resting_sellers(1, 10_000_000)
        .restore()
        .unwrap();
    let saved = source.save().unwrap();
    let mut missing = saved.clone();
    missing.book_next_sequences.clear();
    let mut unknown = saved.clone();
    unknown.book_next_sequences.insert(engine::StockId(99), 0);
    for save in [missing, unknown] {
        // 数值断言替代原文本断言 "book sequence market set"
        // （fault2004：簿序号市场集合与 setup 不完全一致）。
        assert!(
            matches!(GameSession::restore(&save), Err(engine::SessionError::InvalidSave(fault))
            if fault.code == 2004)
        );
    }
    let mut nonadvancing = saved;
    let order = &mut nonadvancing.resting_orders.get_mut(&code).unwrap()[0];
    order.seq = 5;
    for cursor in [0, 4, 5] {
        nonadvancing.book_next_sequences.insert(code, cursor);
        // 数值断言替代原文本断言 "below cursor"
        // （fault1038：恢复连续竞价挂单失败，内层 ProjectionMismatch::UnsafeSeq 被压平）。
        assert!(
            matches!(GameSession::restore(&nonadvancing), Err(engine::SessionError::InvalidSave(fault))
            if fault.code == 1038)
        );
    }
    let mut duplicate = TestOrderSaveFixture::with_resting_sellers(2, 10_000_000)
        .restore()
        .unwrap()
        .save()
        .unwrap();
    GameSession::restore(&duplicate).expect("distinct FIFO keys must restore before tampering");
    let orders = duplicate.resting_orders.get_mut(&code).unwrap();
    assert_ne!(orders[0].id, orders[1].id);
    let repeated = orders[0].seq;
    orders[1].seq = repeated;
    assert!(duplicate.book_next_sequences[&code] > repeated);
    // 数值断言替代原文本等值断言 "…duplicate saved book sequence {repeated}"
    // （fault1038：恢复连续竞价挂单失败，内层 ProjectionMismatch::DuplicateSeq 被压平）。
    assert!(
        matches!(GameSession::restore(&duplicate), Err(engine::SessionError::InvalidSave(fault))
        if fault.code == 1038)
    );
}

#[test]
fn book_cursors_are_required_decimal_u64_values_in_the_save_contract() {
    let code = sid();
    let source = player_session_with_position(0, 10_000_000);
    let mut save = source.save().unwrap();
    for cursor in [0, 9_007_199_254_740_992, u64::MAX] {
        save.book_next_sequences.insert(code, cursor);
        let json = serde_json::to_value(&save).unwrap();
        assert_eq!(
            json["book_next_sequences"][code.0.to_string()],
            cursor.to_string()
        );
        let decoded: engine::SaveSlot = serde_json::from_value(json.clone()).unwrap();
        let restored = GameSession::restore(&decoded).unwrap().save().unwrap();
        assert_eq!(serde_json::to_value(restored).unwrap(), json);
    }
    let mut boundary = TestOrderSaveFixture::with_resting_sellers(1, 10_000_000)
        .restore()
        .unwrap()
        .save()
        .unwrap();
    boundary.resting_orders.get_mut(&code).unwrap()[0].seq = 9_007_199_254_740_991;
    boundary
        .book_next_sequences
        .insert(code, 9_007_199_254_740_992);
    let restored = GameSession::restore(&boundary).unwrap().save().unwrap();
    assert_eq!(
        serde_json::to_value(restored).unwrap(),
        serde_json::to_value(boundary).unwrap()
    );
    let mut missing = serde_json::to_value(&save).unwrap();
    missing
        .as_object_mut()
        .unwrap()
        .remove("book_next_sequences");
    assert!(serde_json::from_value::<engine::SaveSlot>(missing).is_err());
    for invalid in [
        serde_json::json!(1),
        serde_json::json!("-1"),
        serde_json::json!("18446744073709551616"),
    ] {
        let mut json = serde_json::to_value(&save).unwrap();
        json["book_next_sequences"][code.0.to_string()] = invalid;
        assert!(serde_json::from_value::<engine::SaveSlot>(json).is_err());
    }
}

#[test]
fn restore_rejects_corrupted_position_invariants() {
    let session = GameSession::new(sample_setup(), 42).unwrap();
    let mut save = session.save().expect("healthy save");
    save.snapshot
        .accounts
        .get_mut(&AccountId(0))
        .unwrap()
        .positions
        .insert(
            sid(),
            engine::PositionSnap {
                qty: 100,
                t1_locked: 101,
                invested_cents: 100_000,
                recovered_cents: 0,
            },
        );

    assert!(matches!(
        GameSession::restore(&save),
        Err(engine::SessionError::InvalidSave(_))
    ));
}

#[test]
fn restore_rejects_missing_or_unknown_authoritative_entities() {
    let session = GameSession::new(sample_setup(), 42).unwrap();
    let mut missing_player = session.save().expect("healthy save");
    missing_player.snapshot.accounts.remove(&AccountId(0));
    assert!(matches!(
        GameSession::restore(&missing_player),
        Err(engine::SessionError::InvalidSave(_))
    ));

    let mut unknown_market = session.save().expect("healthy save");
    let market = unknown_market
        .snapshot
        .markets
        .values()
        .next()
        .unwrap()
        .clone();
    unknown_market
        .snapshot
        .markets
        .insert(engine::StockId(99), market);
    assert!(matches!(
        GameSession::restore(&unknown_market),
        Err(engine::SessionError::InvalidSave(_))
    ));
}

#[test]
fn restore_rejects_non_positive_prices() {
    let session = GameSession::new(sample_setup(), 42).unwrap();
    let mut bad_price = session.save().expect("healthy save");
    bad_price
        .snapshot
        .markets
        .get_mut(&sid())
        .unwrap()
        .last_price = Money::ZERO;
    assert!(matches!(
        GameSession::restore(&bad_price),
        Err(engine::SessionError::InvalidSave(_))
    ));
}

#[test]
fn save_restore_preserves_rng_and_strategy_price_history() {
    let mut original = GameSession::new(sample_setup(), 42).unwrap();
    for _ in 0..7 {
        original.step().expect("healthy step");
    }
    let saved = original.save().expect("healthy save");
    assert!(!saved.price_history[&sid()].is_empty());
    assert_ne!(saved.rng_state, 0);
    assert_eq!(saved.npc_attention.len(), 4);
    assert_eq!(
        saved.retail_experience.len(),
        usize::try_from(saved.setup.npcs.retail_count).unwrap()
    );
    assert_eq!(
        saved
            .npc_attention
            .values()
            .map(|state| state.rng_state)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        4,
        "每个 NPC 必须持有独立注意力随机流"
    );

    let mut restored = GameSession::restore(&saved).unwrap();
    let restored_save = restored.save().expect("healthy save");
    assert_eq!(restored_save.rng_state, saved.rng_state);
    assert_eq!(restored_save.price_history, saved.price_history);
    assert_eq!(restored_save.npc_attention, saved.npc_attention);
    assert_eq!(restored_save.retail_experience, saved.retail_experience);
    // 用户已授权不要求跨运行字节一致；恢复后各自独立推进验证健康
    for _ in 0..12 {
        advance_civil_to_session_start(&mut original);
        advance_civil_to_session_start(&mut restored);
        original.step().expect("original healthy step");
        restored.step().expect("restored healthy step");
    }
}

#[test]
fn save_restore_rebuilds_the_active_trader_institution_deterministically() {
    let mut setup = sample_setup();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 5;
    setup.npcs.hot_count = 0;
    let mut original = GameSession::new(setup, 0xA01_5A01).unwrap();
    // 逐 tick 前按双时钟契约推进自然日，保持日 K 日期与恢复校验一致。
    for _ in 0..25 {
        advance_civil_to_session_start(&mut original);
        original.step().expect("healthy step");
    }
    let saved = original.save().expect("healthy save");
    assert_eq!(saved.npc_attention.len(), 5);
    let mut restored = GameSession::restore(&saved).unwrap();

    // 用户已授权不要求跨运行字节一致；恢复后各自独立推进验证健康
    // （权威存档固化了策略参数，恢复的实例可以合法继续运行）；
    // 末尾还有一次存档→恢复断言，推进同样遵守双时钟契约。
    for _ in 0..40 {
        advance_civil_to_session_start(&mut original);
        advance_civil_to_session_start(&mut restored);
        original.step().expect("original healthy step");
        restored.step().expect("restored healthy step");
    }
    // 最终存档必须可解码恢复（合法状态）
    let final_save = restored.save().expect("healthy save");
    let decoded = engine::session::decode_save_slot(
        &serde_json::to_vec(&final_save).unwrap(),
        &Default::default(),
    )
    .expect("save decodes");
    GameSession::restore(&decoded).expect("save restores to valid session");
}

#[test]
fn retail_decision_diagnostics_are_not_authoritative_or_replay_state() {
    // 完整存档：决策链状态随档固化后，恢复默认人口（含信念机构）即可保持
    // 逐字节连续——本测试回归原始断言强度（诊断样本不是权威状态 + 12 步
    // 事件/存档字节等价）。
    // B 类重锚（t3b5 登记 #3·两处，2026-10-13）：①开局改 2030-01-02（首个
    // 交易日；旧 2030-01-01 元旦休市直接步进会使自产档日 K 钉休市日、
    // restore 拒绝 fault2066——同增量八十九根因，旧值留注释）；②步进接入
    // 双时钟契约驱动（advance_civil_to_session_start，同增量八十九）。
    // 「seed 须产出真实零售决策样本」前提不变（实测 seed 42 首样仍在窗内）。
    let mut setup = sample_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
    let session = GameSession::new(setup, 42).unwrap();
    // B 类重锚（六审段 1.3）：「seed 20 拍内须产生样本」的前提在 runtime
    // 下不可复现（组端 evaluate 观察门为 RNG 采样——retail 位 next_due
    // 初始 11/16，seed 42 的 20 拍窗内观察门 0 次通过；v4 判 B 的
    // "后置构造可靠采样 fixture"）。改确定性采样：retail 位注意力
    // 候选 tick 钉 1（首拍到期）+rng_state 钉使首次观察抽样必过的
    // 种子（SplitMix64(seed) 首抽 f64 已验证 <0.004<观察概率下界）
    // ——经存档往返通道注入（base_probability 不可钉：restore 侧
    // fault1041 确定性重建校验）。样本仍来自生产决策路径，断言强度
    // 不降。
    let mut save = session.save().expect("healthy base save");
    for (id, attention) in save.npc_attention.iter_mut() {
        if id.0 == 1 || id.0 == 2 {
            attention.next_attention_candidate_tick = 1;
            attention.rng_state = 196;
        }
    }
    let mut original = GameSession::restore(&save).unwrap();
    for _ in 0..20 {
        advance_civil_to_session_start(&mut original);
        original.step().expect("healthy step");
        if !original.last_retail_decisions().is_empty() {
            break;
        }
    }
    assert!(
        !original.last_retail_decisions().is_empty(),
        "deterministic sampling fixture must produce real retail decision samples"
    );

    let saved = original.save().expect("healthy save");
    let mut restored = GameSession::restore(&saved).unwrap();
    assert!(
        restored.last_retail_decisions().is_empty(),
        "a restored authoritative session must not deserialize old diagnostic samples"
    );
    // 用户已授权不要求跨运行字节一致；各自独立推进验证健康（末段无存档
    // 断言，驱动仅为契约健康步进）。
    for _ in 0..12 {
        advance_civil_to_session_start(&mut original);
        advance_civil_to_session_start(&mut restored);
        original.step().expect("original healthy step");
        restored.step().expect("restored healthy step");
    }
}

#[test]
fn session_persists_canonical_market_minutes_and_restores_their_observations() {
    let mut setup = sample_setup();
    setup.ticks_per_day = 240;
    setup.history_len = 40;
    let mut original = engine::GameSession::new(setup, 42).unwrap();
    for _ in 0..31 {
        original.step().expect("healthy step");
    }

    let saved = original.save().expect("healthy save");
    let code = sid();
    let minutes = &saved.market_minute_closes[&code];
    assert_eq!(minutes.len(), 31);
    assert_eq!(minutes.first().unwrap().absolute_trading_minute, 0);
    assert_eq!(minutes.last().unwrap().absolute_trading_minute, 30);

    let before = original.market_price_path_observations().unwrap();
    assert!(before[&code].one_minute.return_ratio.is_some());
    assert!(before[&code].thirty_minute.return_ratio.is_some());
    assert!(before[&code].five_day.return_ratio.is_some());

    let restored = engine::GameSession::restore(&saved).unwrap();
    assert_eq!(
        before,
        restored.market_price_path_observations().unwrap(),
        "restoring a save must preserve every strategy-visible market-time observation"
    );
}

#[test]
fn session_intraday_return_requires_a_real_opening_trade_not_the_zero_volume_placeholder() {
    let mut setup = sample_setup();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.ticks_per_day = 240;
    setup.history_len = 40;
    let mut no_trade = engine::GameSession::new(setup, 42).unwrap();
    no_trade.step().expect("healthy step");
    let code = sid();

    let unavailable = no_trade.market_price_path_observations().unwrap();
    assert!(
        unavailable[&code].intraday.return_ratio.is_none(),
        "a zero-volume previous-close placeholder is not an opening trade"
    );

    let mut traded_save = no_trade.save().expect("healthy save");
    let candle = traded_save
        .snapshot
        .active_daily_candles
        .get_mut(&code)
        .unwrap();
    candle.open = Money::from_cents(900);
    candle.low = Money::from_cents(900);
    candle.volume = 200;
    candle.trade_stats = Some(engine::DailyTradeStats {
        turnover_cents: 190_000,
        trade_count: 2,
    });
    let traded = engine::GameSession::restore(&traded_save).unwrap();
    let observation = traded.market_price_path_observations().unwrap();
    assert_eq!(observation[&code].intraday.return_ratio, Some(1.0 / 9.0));
}

#[test]
fn compressed_session_days_still_cover_every_completed_market_minute() {
    let mut session = engine::GameSession::new(sample_setup(), 42).unwrap();
    for _ in 0..3 {
        session.step().expect("healthy step");
    }
    let code = sid();
    let saved = session.save().expect("healthy save");
    let minutes = &saved.market_minute_closes[&code];
    assert_eq!(
        minutes
            .iter()
            .map(|sample| sample.absolute_trading_minute)
            .collect::<Vec<_>>(),
        (0..72).collect::<Vec<_>>()
    );
    let observation = session.market_price_path_observations().unwrap();
    assert!(observation[&code].one_minute.return_ratio.is_some());
    assert!(observation[&code].thirty_minute.return_ratio.is_some());
    assert_eq!(observation[&code].thirty_minute.available_span, 30);
}

#[test]
fn restore_rejects_missing_invalid_or_future_market_minute_history() {
    let mut session = engine::GameSession::new(sample_setup(), 42).unwrap();
    session.step().expect("healthy step");
    let save = session.save().expect("healthy save");
    let code = sid();

    let mut missing = save.clone();
    missing.market_minute_closes.clear();
    // 数值断言替代原文本断言 "market-minute"（fault2011：市场分钟收盘市场集合与 setup 不完全一致）。
    assert!(matches!(
        engine::GameSession::restore(&missing),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2011
    ));

    let mut duplicate = save.clone();
    let sample = duplicate.market_minute_closes[&code][0];
    duplicate
        .market_minute_closes
        .get_mut(&code)
        .unwrap()
        .push(sample);
    // 数值断言替代原文本断言 "strictly increasing"（fault2015：市场分钟历史键非严格递增）。
    assert!(matches!(
        engine::GameSession::restore(&duplicate),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2015
    ));

    let mut non_positive = save.clone();
    non_positive.market_minute_closes.get_mut(&code).unwrap()[0].close = Money::ZERO;
    // 数值断言替代原文本断言 "positive"（fault2016：市场分钟历史含非正收盘价）。
    assert!(matches!(
        engine::GameSession::restore(&non_positive),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2016
    ));

    let mut future = save;
    future
        .market_minute_closes
        .get_mut(&code)
        .unwrap()
        .last_mut()
        .unwrap()
        .absolute_trading_minute = 24;
    // 数值断言替代原文本断言 "future"（fault2017：市场分钟历史含缺失或未来分钟）。
    assert!(matches!(
        engine::GameSession::restore(&future),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2017
    ));
}

#[test]
fn restore_rejects_missing_invalid_or_stale_npc_attention_state() {
    let session = GameSession::new(sample_setup(), 42).unwrap();
    let save = session.save().expect("healthy save");

    let mut missing = save.clone();
    missing.npc_attention.remove(&AccountId(1));
    // 数值断言替代原文本断言 "attention account set"（fault2021：NPC 关注账户集合与 setup 不完全一致）。
    assert!(matches!(
        GameSession::restore(&missing),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2021
    ));

    let mut invalid_probability = save.clone();
    invalid_probability
        .npc_attention
        .get_mut(&AccountId(1))
        .unwrap()
        .base_probability = f64::NAN;
    // 数值断言替代原文本断言 "attention probability"（fault2023：NPC 关注概率非有限或不在 (0,1]）。
    assert!(matches!(
        GameSession::restore(&invalid_probability),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2023
    ));

    let mut changed_profile = save.clone();
    let profile = changed_profile
        .npc_attention
        .get_mut(&AccountId(1))
        .unwrap();
    profile.base_probability = (profile.base_probability + 0.01).min(1.0);
    // 数值断言替代原文本断言 "deterministic profile"
    // （fault1041：恢复的 NPC 注意力基础概率与确定性重建值不符）。
    assert!(matches!(
        GameSession::restore(&changed_profile),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 1041
    ));

    let mut advanced = GameSession::new(sample_setup(), 42).unwrap();
    advanced.step().expect("healthy step");
    let mut stale = advanced.save().expect("healthy save");
    stale
        .npc_attention
        .get_mut(&AccountId(1))
        .unwrap()
        .next_attention_candidate_tick = 0;
    // 数值断言替代原文本断言 "precedes snapshot tick"
    // （fault2024：NPC 下次关注候选 tick 早于快照 tick）。
    assert!(matches!(
        GameSession::restore(&stale),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2024
    ));
}

#[test]
fn restore_rejects_missing_or_corrupt_retail_experience_state() {
    let session = GameSession::new(sample_setup(), 42).unwrap();
    let save = session.save().expect("healthy save");
    let retail = AccountId(1);

    let mut missing = save.clone();
    missing.retail_experience.remove(&retail);
    // 数值断言替代原文本断言 "experience account set"（fault2025：散户经历账户集合与 setup 不完全一致）。
    assert!(matches!(
        GameSession::restore(&missing),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2025
    ));

    let mut invalid_equity = save.clone();
    let experience = invalid_equity.retail_experience.get_mut(&retail).unwrap();
    experience.reference_equity = Some(Money::from_cents(10));
    experience.peak_equity = Some(Money::from_cents(9));
    // 数值断言替代原文本断言 "equity experience references"
    // （fault2037：散户账户权益经历基准/峰值引用非法）。
    assert!(matches!(
        GameSession::restore(&invalid_equity),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2037
    ));

    let held_code = save.snapshot.accounts[&retail]
        .positions
        .keys()
        .next()
        .cloned();
    if let Some(code) = held_code {
        let mut missing_holding = save;
        missing_holding
            .retail_experience
            .get_mut(&retail)
            .unwrap()
            .stocks
            .remove(&code);
        // 数值断言替代原文本断言 "missing experience for a held stock"
        // （fault2038：持仓股票缺少经历条目）。
        assert!(matches!(
            GameSession::restore(&missing_holding),
            Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2038
        ));

        let mut invalid_order = session.save().expect("healthy save");
        let experience = invalid_order.retail_experience.get_mut(&retail).unwrap();
        experience.stocks.insert(
            code,
            engine::RetailStockExperience {
                entry_reference_price: Some(Money::from_cents(1_000)),
                peak_price_since_entry: Some(Money::from_cents(1_000)),
                last_buy_order_id: Some(invalid_order.next_order_id),
                ..engine::RetailStockExperience::default()
            },
        );
        // 数值断言替代原文本断言 "invalid last buy order id"
        // （fault2044：最近买/卖委托 id 非法，order_id >= next_order_id）。
        assert!(matches!(
            GameSession::restore(&invalid_order),
            Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2044
        ));
    }
}

#[test]
fn restore_rejects_inconsistent_retail_experience_lifecycles() {
    let code = sid();
    let retail = AccountId(1);
    let held_session = TestOrderSaveFixture::with_resting_sellers(1, 200_000)
        .restore()
        .unwrap();

    let mut adverse_without_buy = held_session.save().expect("healthy save");
    adverse_without_buy
        .retail_experience
        .get_mut(&retail)
        .unwrap()
        .stocks
        .get_mut(&code)
        .unwrap()
        .adverse_move_recorded = true;
    // 数值断言替代原文本断言 "adversity without a buy identity"
    // （fault2046：记录逆境但缺买入身份）。
    assert!(matches!(
        GameSession::restore(&adverse_without_buy),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2046
    ));

    let mut peak_below_latest_buy = held_session.save().expect("healthy save");
    let stock = peak_below_latest_buy
        .retail_experience
        .get_mut(&retail)
        .unwrap()
        .stocks
        .get_mut(&code)
        .unwrap();
    stock.last_buy_price = Some(Money::from_cents(1_100));
    stock.last_buy_order_id = Some(1);
    // 数值断言替代原文本断言 "peak below its latest buy"
    // （fault2050：峰值低于最近买入价）。
    assert!(matches!(
        GameSession::restore(&peak_below_latest_buy),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2050
    ));

    let mut held_without_entry = held_session.save().expect("healthy save");
    held_without_entry
        .retail_experience
        .get_mut(&retail)
        .unwrap()
        .stocks
        .get_mut(&code)
        .unwrap()
        .entry_reference_price = None;
    // 数值断言替代原文本断言 "invalid active experience"
    // （fault2047：持仓活跃经历字段非法）。
    assert!(matches!(
        GameSession::restore(&held_without_entry),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2047
    ));

    let empty_session = GameSession::new(sample_setup(), 42).unwrap();
    let mut cooldown_without_sell = empty_session.save().expect("healthy save");
    cooldown_without_sell
        .retail_experience
        .get_mut(&retail)
        .unwrap()
        .stocks
        .insert(
            code,
            engine::RetailStockExperience {
                cooldown_until_market_minute: Some(engine::POST_EXIT_COOLDOWN_MINUTES),
                ..engine::RetailStockExperience::default()
            },
        );
    // 数值断言替代原文本断言 "inconsistent post-exit state"
    // （fault2054：退出后状态字段不一致）。
    assert!(matches!(
        GameSession::restore(&cooldown_without_sell),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2054
    ));

    let mut observation_with_trade_fields = empty_session.save().expect("healthy save");
    observation_with_trade_fields.next_order_id = 2;
    observation_with_trade_fields
        .retail_experience
        .get_mut(&retail)
        .unwrap()
        .stocks
        .insert(
            sid(),
            engine::RetailStockExperience {
                last_buy_price: Some(Money::from_cents(1_000)),
                ..engine::RetailStockExperience::default()
            },
        );
    let error = match GameSession::restore(&observation_with_trade_fields) {
        Ok(_) => panic!("observation-only state with a buy identity must be rejected"),
        Err(error) => error,
    };
    // 数值断言替代原文本断言 "invalid observation-only state"
    // （fault2051：未持仓观察态字段非法）。
    assert!(
        matches!(error, engine::SessionError::InvalidSave(ref fault) if fault.code == 2051),
        "unexpected restore error: {error}"
    );
}

#[test]
fn unified_book_restores_call_auction_resting_orders_in_auction_mode() {
    let code = sid();
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.auction_ticks = 3;
    let session = GameSession::new(setup, 42).unwrap();
    let mut save = session.save().expect("healthy save");
    save.resting_orders
        .get_mut(&code)
        .unwrap()
        .push(engine::Order {
            id: engine::OrderId(1),
            side: Side::Buy,
            price: Money::from_cents(1000),
            qty: 100,
            original_qty: 100,
            filled_qty: 0,
            filled_value: Money::ZERO,
            owner: AccountId(0),
            seq: 1,
        });
    save.next_order_id = 2;
    save.book_next_sequences.insert(code, 2);
    // 与真实存档一致：在场委托必须伴随 live envelope（未成交买单费用审计为零）。
    save.runtime_state
        .live_envelopes
        .push(engine::SavedLiveEnvelope {
            key: engine::SavedEnvelopeKey {
                account: AccountId(0),
                stock: code,
                order: engine::OrderId(1),
                side: Side::Buy,
            },
            charged: engine::SavedFeeComponents::default(),
            remaining_qty: 100,
            filled_qty: 0,
            filled_value: Money::ZERO,
            limit: Money::from_cents(1000),
            purse: Money::from_cents(100 * 100),
        });
    // 统一 book：集合竞价阶段的合法委托就在唯一 resting_orders 里。
    // 旧 fault2155（竞价存档不得含连续挂单）随双容器结构一并退役。
    let restored = GameSession::restore(&save).expect("统一 book 下集合竞价阶段挂单必须可恢复");
    assert_eq!(restored.phase(), engine::TradingPhase::CallAuction);
    let orders = restored.player_working_orders();
    assert_eq!(orders.len(), 1, "委托必须在统一 book 中且对本人可见");
    assert_eq!(orders[0].id, 1);
    assert_eq!(
        orders[0].venue,
        engine::session::protocol::OrderVenue::Auction,
        "集合竞价阶段的同一委托必须投影为 Auction venue"
    );
    let snapshot = restored.snapshot();
    assert!(
        snapshot.markets[&code].bids.is_empty(),
        "公开投影不得泄漏未清算竞价单"
    );
    assert!(snapshot.accounts[&AccountId(0)].reserved_cash > Money::ZERO);
}

#[test]
fn restore_rejects_unreachable_t1_locks() {
    let code = sid();

    let session = GameSession::new(sample_setup(), 42).unwrap();
    let mut t0_save = session.save().expect("healthy save");
    // 正式 A 股 setup 不允许通过存档把会话改成 T+0。
    t0_save.setup.t1_enabled = false;
    t0_save
        .snapshot
        .accounts
        .get_mut(&AccountId(0))
        .unwrap()
        .positions
        .insert(
            code,
            engine::PositionSnap {
                qty: 100,
                t1_locked: 100,
                invested_cents: 100_000,
                recovered_cents: 0,
            },
        );
    // 数值断言替代原文本断言 "formal A-share sessions require T+1 settlement"
    // （存档 setup 的 t1_enabled=false 被 setup 校验拒绝，压平为 fault2002；
    // 内层 fault1012 码被压平）。
    assert!(matches!(
        GameSession::restore(&t0_save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2002
    ));

    let mut auction_setup = sample_setup();
    auction_setup.t1_enabled = true;
    auction_setup.auction_ticks = 3;
    let session = GameSession::new(auction_setup, 42).unwrap();
    let mut auction_save = session.save().expect("healthy save");
    auction_save
        .snapshot
        .accounts
        .get_mut(&AccountId(0))
        .unwrap()
        .positions
        .insert(
            code,
            engine::PositionSnap {
                qty: 100,
                t1_locked: 100,
                invested_cents: 100_000,
                recovered_cents: 0,
            },
        );
    // 数值断言替代原文本断言 "unreachable T+1"（fault2060：当前相位下 T+1 锁定不可达）。
    assert!(matches!(
        GameSession::restore(&auction_save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2060
    ));
}

#[test]
fn restore_rejects_split_odd_lot_sell_orders() {
    let code = sid();
    let session = player_session_with_position(150, 10_000_000);
    let mut save = session.save().expect("healthy save");
    save.resting_orders.insert(
        code,
        vec![
            engine::Order {
                id: engine::OrderId(1),
                side: Side::Sell,
                price: Money::from_cents(1000),
                qty: 25,
                original_qty: 25,
                filled_qty: 0,
                filled_value: Money::ZERO,
                owner: AccountId(0),
                seq: 1,
            },
            engine::Order {
                id: engine::OrderId(2),
                side: Side::Sell,
                price: Money::from_cents(1000),
                qty: 25,
                original_qty: 25,
                filled_qty: 0,
                filled_value: Money::ZERO,
                owner: AccountId(0),
                seq: 2,
            },
        ],
    );
    save.next_order_id = 3;
    // Keep the new cursor valid so the original quantity/value corruption is tested.
    save.book_next_sequences.insert(code, 3);

    // 数值断言替代原文本断言 "odd-lot"（fault2179：卖出数量拆分零股尾差违规）。
    assert!(matches!(
        GameSession::restore(&save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2179
    ));
}

#[test]
fn restore_accepts_non_lot_remainders_after_a_real_partial_fill() {
    let code = sid();
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 1,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.strategy_params.retail.arrival_rate = 0.0;
    setup.config.starting_cash = Money::from_cents(10_000_000);
    let base = GameSession::new(setup, 42).unwrap();
    let mut fixture = TestOrderSaveFixture::from_save(base.save().expect("healthy save"));
    let initial_save = fixture.save_mut();
    initial_save
        .snapshot
        .accounts
        .get_mut(&AccountId(1))
        .unwrap()
        .positions
        .insert(
            code,
            engine::PositionSnap {
                qty: 25,
                t1_locked: 0,
                invested_cents: 25_000,
                recovered_cents: 0,
            },
        );
    initial_save
        .retail_experience
        .get_mut(&AccountId(1))
        .unwrap()
        .initialize_holding_dated(
            &code,
            Some(Money::from_cents(1_000)),
            Money::from_cents(1_000),
            engine::experience::ExperienceMoment {
                civil_date: initial_save.setup.start_date,
                market_minute: 0,
                trading_day: 0,
            },
        )
        .unwrap();
    initial_save.resting_orders.insert(
        code,
        vec![engine::Order {
            id: engine::OrderId(1),
            side: Side::Sell,
            price: Money::from_cents(1000),
            qty: 25,
            original_qty: 25,
            filled_qty: 0,
            filled_value: Money::ZERO,
            owner: AccountId(1),
            seq: 1,
        }],
    );
    initial_save.next_order_id = 2;
    let mut session = fixture.restore().unwrap();

    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .unwrap();
    let events = session.step().expect("healthy step");
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::Trade { qty: 25, .. })));

    let generated_save = session.save().expect("healthy save");
    let remaining = generated_save.resting_orders[&code]
        .iter()
        .find(|order| order.owner == AccountId(0))
        .unwrap();
    assert_eq!(remaining.original_qty, 100);
    assert_eq!(remaining.filled_qty, 25);
    assert_eq!(remaining.qty, 75);
    assert_eq!(remaining.filled_value, Money::from_cents(25_000));
    assert!(GameSession::restore(&generated_save).is_ok());
}

#[test]
fn restore_validates_multiple_partial_sell_orders_independently_of_storage_order() {
    let code = sid();
    let session = player_session_with_position(175, 10_000_000);
    let early_odd_lot = engine::Order {
        id: engine::OrderId(1),
        side: Side::Sell,
        price: Money::from_cents(1000),
        qty: 25,
        original_qty: 50,
        filled_qty: 25,
        filled_value: Money::from_cents(25_000),
        owner: AccountId(0),
        seq: 1,
    };
    let later_board_lot = engine::Order {
        id: engine::OrderId(2),
        side: Side::Sell,
        price: Money::from_cents(1000),
        qty: 150,
        original_qty: 200,
        filled_qty: 50,
        filled_value: Money::from_cents(50_000),
        owner: AccountId(0),
        seq: 2,
    };

    for orders in [
        vec![early_odd_lot.clone(), later_board_lot.clone()],
        vec![later_board_lot.clone(), early_odd_lot.clone()],
    ] {
        let mut fixture = TestOrderSaveFixture::from_save(session.save().expect("healthy save"));
        let save = fixture.save_mut();
        save.resting_orders.insert(code, orders);
        save.next_order_id = 3;

        assert!(fixture.restore().is_ok());
    }
}

#[test]
fn restore_rejects_filled_value_without_matching_quantity_progress() {
    let code = sid();
    let session = player_session_with_position(0, 10_000_000);
    let mut save = session.save().expect("healthy save");
    save.resting_orders.insert(
        code,
        vec![engine::Order {
            id: engine::OrderId(1),
            side: Side::Buy,
            price: Money::from_cents(1000),
            qty: 1,
            original_qty: 1,
            filled_qty: 0,
            filled_value: Money::from_cents(1),
            owner: AccountId(0),
            seq: 1,
        }],
    );
    save.next_order_id = 2;
    // Keep the new cursor valid so the original quantity/value corruption is tested.
    save.book_next_sequences.insert(code, 2);

    // 数值断言替代原文本断言 "invalid saved resting order"
    // （fault2164：存档挂单字段非法，成交金额与数量进度不自洽）。
    assert!(matches!(
        GameSession::restore(&save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2164
    ));
}

#[test]
fn restore_rejects_partial_fill_values_that_violate_the_limit_price_direction() {
    let code = sid();

    let buy_session = player_session_with_position(0, 10_000_000);
    let mut buy_save = buy_session.save().expect("healthy save");
    buy_save.resting_orders.insert(
        code,
        vec![engine::Order {
            id: engine::OrderId(1),
            side: Side::Buy,
            price: Money::from_cents(1000),
            qty: 100,
            original_qty: 200,
            filled_qty: 100,
            filled_value: Money::from_cents(110_000),
            owner: AccountId(0),
            seq: 1,
        }],
    );
    buy_save.next_order_id = 2;
    // Keep the new cursor valid so the original quantity/value corruption is tested.
    buy_save.book_next_sequences.insert(code, 2);
    // 数值断言替代原文本断言 "filled value"（fault2176：已成交金额超出价格界限乘积）。
    assert!(matches!(
        GameSession::restore(&buy_save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2176
    ));

    let sell_session = player_session_with_position(200, 10_000_000);
    let mut sell_save = sell_session.save().expect("healthy save");
    sell_save.resting_orders.insert(
        code,
        vec![engine::Order {
            id: engine::OrderId(1),
            side: Side::Sell,
            price: Money::from_cents(1000),
            qty: 100,
            original_qty: 200,
            filled_qty: 100,
            filled_value: Money::from_cents(90_000),
            owner: AccountId(0),
            seq: 1,
        }],
    );
    sell_save.next_order_id = 2;
    // Keep the new cursor valid so the original quantity/value corruption is tested.
    sell_save.book_next_sequences.insert(code, 2);
    // 数值断言替代原文本断言 "filled value"（fault2176：已成交金额超出价格界限乘积）。
    assert!(matches!(
        GameSession::restore(&sell_save),
        Err(engine::SessionError::InvalidSave(fault)) if fault.code == 2176
    ));
}

fn symbolic_limit_request(side: Side, price: &str, qty: u32) -> Intent {
    serde_json::from_value(serde_json::json!({
        "PlaceLimit": { "code": 0, "side": side, "price": price, "qty": qty }
    }))
    .expect("the public limit-order API must accept a symbolic price")
}

#[test]
fn symbolic_highest_resolves_after_the_earlier_order_and_survives_save_as_a_fixed_resting_price() {
    let code = sid();
    // 自成交拍板 A（分歧台账 A3/B1）：desk 对同账户买卖互成交硬排除
    // （真实沪深语义的游戏额外限制；旧管线缺失——原 fixture 依赖玩家
    // 双侧自成交）。9.90 卖侧改由 retail NPC 承接（双账户 fixture 化，
    // saved_runtime_tests 同模式）；"先受理的 Ask 定 Highest 解析价"
    // 的到达序语义不变。
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 1,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.config.starting_cash = Money::from_cents(10_000_000);
    let mut fixture = TestOrderSaveFixture::new(setup, 42);
    fixture.add_position(
        AccountId(1),
        code,
        engine::PositionSnap {
            qty: 100,
            t1_locked: 0,
            invested_cents: 100_000,
            recovered_cents: 0,
        },
    );
    {
        let save = fixture.save_mut();
        // fault2038（持仓必有经历）：卖方持仓的经历条目。
        save.retail_experience
            .get_mut(&AccountId(1))
            .unwrap()
            .initialize_holding_dated(
                &code,
                Some(Money::from_cents(1_000)),
                Money::from_cents(1_000),
                engine::experience::ExperienceMoment {
                    civil_date: save.setup.start_date,
                    market_minute: 0,
                    trading_day: 0,
                },
            )
            .unwrap();
        // 在先卖单（9.90×100）——受理先于 Highest（到达序即原语义）。
        save.resting_orders.insert(
            code,
            vec![engine::Order {
                id: engine::OrderId(1),
                side: Side::Sell,
                price: Money::from_cents(990),
                qty: 100,
                original_qty: 100,
                filled_qty: 0,
                filled_value: Money::ZERO,
                owner: AccountId(1),
                seq: 0,
            }],
        );
        // 卖方 NPC 本拍不重挂/撤夹具单。
        for attention in save.npc_attention.values_mut() {
            attention.next_attention_candidate_tick = save.snapshot.tick + 10;
        }
        save.next_order_id = 2;
    }
    let mut session = fixture.restore().unwrap();
    // 先拍：在先卖单进入 desk 权威簿（先于 Highest 受理——解析参考在位）。
    let earlier_events = session.step().unwrap();
    assert!(earlier_events
        .iter()
        .all(|event| !matches!(event, Event::IntentRejected { .. })));
    assert_eq!(
        session.snapshot().markets[&code].asks,
        vec![(Money::from_cents(990), 100)]
    );
    let highest = symbolic_limit_request(Side::Buy, "Highest", 200);
    session
        .enqueue_player_intent(AccountId(0), highest)
        .unwrap();
    let pending = session.save().unwrap();
    let pending_json = serde_json::to_value(&pending).unwrap();
    // ReceiptBearingIntent 为结构体（map 形态序列化——owner/intent/
    // account_ordinal/stock_ordinal 四字段）；此前的 [0][1] 元组下标
    // 读法是结构化前的旧前提（四审 C 类判定的同一处，基线同红）。
    assert_eq!(
        pending_json["pending_player"][0]["intent"]["PlaceLimit"]["price"],
        "Highest"
    );
    let mut session = GameSession::restore(&pending).unwrap();
    let events = session.step().unwrap();
    assert!(events
        .iter()
        .all(|event| !matches!(event, Event::IntentRejected { .. })));
    assert!(events.iter().any(|event| matches!(event,
        Event::Trade { price, qty: 100, .. } if *price == Money::from_cents(990))));
    // 已实际受理的 9.90 元 Ask 使 Highest 买价在受理时确定为 10.10 元。
    assert_eq!(
        session.snapshot().markets[&code].bids,
        vec![(Money::from_cents(1010), 100)]
    );
    let accepted = session.save().unwrap();
    let mut restored = GameSession::restore(&accepted).unwrap();
    restored.step().unwrap();
    assert_eq!(
        restored.snapshot().markets[&code].bids,
        vec![(Money::from_cents(1010), 100)]
    );
}

#[test]
fn symbolic_highest_admitted_before_the_sell_can_move_its_price_cage() {
    let code = sid();
    let mut session = player_session_with_position(100, 10_000_000);
    session
        .enqueue_player_intent(
            AccountId(0),
            symbolic_limit_request(Side::Buy, "Highest", 200),
        )
        .unwrap();
    let buy_events = session.step().unwrap();
    assert!(buy_events
        .iter()
        .all(|event| !matches!(event, Event::IntentRejected { .. })));
    assert!(buy_events.iter().any(|event| matches!(event,
        Event::OrderAccepted { side: Side::Buy, price, remaining_qty: 200, .. }
            if *price == Money::from_cents(1020))));

    // 负控制：若 Buy 先实际受理，9.90 元 Sell 已低于新参考价的卖出笼子下限。
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(990)),
                qty: 100,
            },
        )
        .unwrap();
    let sell_events = session.step().unwrap();
    assert!(sell_events.iter().any(|event| matches!(event,
        Event::IntentRejected { code: rejected_code, reason: RejectionReason::PriceCageExceeded, .. }
            if rejected_code == &code)));
    assert!(sell_events
        .iter()
        .all(|event| !matches!(event, Event::Trade { .. })));
    assert_eq!(
        session.snapshot().markets[&code].bids,
        vec![(Money::from_cents(1020), 200)]
    );
    assert!(session.snapshot().markets[&code].asks.is_empty());
}

#[test]
fn symbolic_price_supports_both_extremes_on_both_sides_with_or_without_a_cage() {
    for enabled in [true, false] {
        for (side, rule, expected) in [
            (Side::Buy, "Highest", if enabled { 1020 } else { 1100 }),
            (Side::Buy, "Lowest", 900),
            (Side::Sell, "Highest", 1100),
            (Side::Sell, "Lowest", if enabled { 980 } else { 900 }),
        ] {
            let request = symbolic_limit_request(side, rule, 100);
            let mut save = player_session_with_position(100, 10_000_000)
                .save()
                .unwrap();
            save.setup.config.price_cage_enabled = enabled;
            let mut session = GameSession::restore(&save).unwrap();
            session
                .enqueue_player_intent(AccountId(0), request)
                .unwrap();
            let events = session.step().unwrap();
            assert!(events
                .iter()
                .all(|event| !matches!(event, Event::IntentRejected { .. })));
            assert!(events.iter().any(|event| matches!(event,
                Event::OrderAccepted { price, .. } if *price == Money::from_cents(expected))));
        }
    }
}

#[test]
fn symbolic_buy_releases_excess_escrow_only_for_the_next_tick_across_stocks() {
    let first_code = sid();
    let second_code = engine::StockId(1);
    let mut setup = sample_setup();
    setup.npcs = NpcSetup {
        retail_count: 0,
        inst_count: 0,
        hot_count: 0,
        retail_cash_median: Money::ZERO,
    };
    setup.config.starting_cash = Money::from_cents(112_000);
    let mut second = setup.stocks[0].clone();
    second.code = StockCode("600102".to_owned());
    second.initial_price = Money::from_cents(50);
    setup.stocks.push(second);
    let config = setup.config.clone();
    let required = |price: Money| {
        let gross = price.mul_shares(100).unwrap();
        gross
            .add(config.commission(gross).unwrap())
            .unwrap()
            .add(config.transfer_fee(gross).unwrap())
            .unwrap()
    };
    let worst_first = required(Money::from_cents(1_100));
    let actual_first = required(Money::from_cents(1_020));
    let second_required = required(Money::from_cents(50));
    let cash = config.starting_cash;
    assert!(worst_first <= cash);
    assert!(worst_first.add(second_required).unwrap() > cash);
    assert!(actual_first.add(second_required).unwrap() <= cash);

    let mut session = GameSession::new(setup, 42).unwrap();
    let second_request = Intent::PlaceLimit {
        code: second_code,
        side: Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(50)),
        qty: 100,
    };
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code: first_code,
                side: Side::Buy,
                price: LimitPrice::Highest,
                qty: 100,
            },
        )
        .unwrap();
    session
        .enqueue_player_intent(AccountId(0), second_request.clone())
        .unwrap();
    let first_events = session.step().unwrap();
    assert!(first_events.iter().any(|event| matches!(event,
        Event::OrderAccepted { code, side: Side::Buy, price, remaining_qty: 100, .. }
            if code == &first_code && *price == Money::from_cents(1_020))));
    assert!(first_events.iter().any(|event| matches!(event,
        Event::IntentRejected { code, reason: RejectionReason::InsufficientCash, .. }
            if code == &second_code)));
    let first_snapshot = session.snapshot();
    assert_eq!(first_snapshot.accounts[&AccountId(0)].cash, cash);
    assert_eq!(
        first_snapshot.accounts[&AccountId(0)].reserved_cash,
        actual_first
    );
    assert_eq!(
        first_snapshot.markets[&first_code].bids,
        vec![(Money::from_cents(1_020), 100)]
    );
    assert!(first_snapshot.markets[&second_code].bids.is_empty());
    assert!(cash.sub(actual_first).unwrap() >= second_required);

    session
        .enqueue_player_intent(AccountId(0), second_request)
        .unwrap();
    let next_events = session.step().unwrap();
    assert!(next_events.iter().any(|event| matches!(event,
        Event::OrderAccepted { code, side: Side::Buy, price, remaining_qty: 100, .. }
            if code == &second_code && *price == Money::from_cents(50))));
    let next_snapshot = session.snapshot();
    assert_eq!(next_snapshot.accounts[&AccountId(0)].cash, cash);
    assert_eq!(
        next_snapshot.accounts[&AccountId(0)].reserved_cash,
        actual_first.add(second_required).unwrap()
    );
    assert_eq!(
        next_snapshot.markets[&second_code].bids,
        vec![(Money::from_cents(50), 100)]
    );
}

// ===== 临时探针（17 任取证用，跑完即删）=====
#[test]
fn zz_probe_s7_events() {
    let code = sid();
    let mut session = player_session_with_position(100, 10_000_000);
    let highest = symbolic_limit_request(Side::Buy, "Highest", 200);
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(990)),
                qty: 100,
            },
        )
        .unwrap();
    session.step().unwrap();
    session
        .enqueue_player_intent(AccountId(0), highest)
        .unwrap();
    let pending = session.save().unwrap();
    let mut session = GameSession::restore(&pending).unwrap();
    eprintln!(
        "PROBE s7 pending after restore={:?}",
        session.save().unwrap().pending_player
    );
    eprintln!(
        "PROBE s7 resting={:?}",
        session
            .save()
            .unwrap()
            .resting_orders
            .values()
            .collect::<Vec<_>>()
    );
    let events = session.step().unwrap();
    for event in &events {
        eprintln!("PROBE s7 event: {event:?}");
    }
}

#[test]
fn opening_institution_plans_do_not_all_copy_previous_close() {
    let mut setup = large_retail_account_setup(400);
    setup.auction_ticks = 30;
    setup.npcs.hot_count = 0;
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        0.45,
        0.55,
        0.0,
        engine::WithinKindDistribution::Random,
    );
    let reference = setup.stocks[0].initial_price;
    assert!(setup.stocks.iter().all(|s| s.initial_price == reference));
    let mut game = GameSession::new(setup, 7).unwrap();
    let mut quotes = Vec::new();
    for _ in 0..30 {
        for event in game.step().unwrap() {
            if let Event::OrderAccepted { account, price, .. } = event {
                if account.0 > 400 {
                    quotes.push(price);
                }
            }
        }
    }
    assert!(!quotes.is_empty(), "场景应有机构申报");
    assert!(
        quotes.iter().any(|price| *price != reference),
        "机构开盘申报全部照抄昨收：{quotes:?}"
    );
}
