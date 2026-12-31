use super::*;

#[path = "dedupe_tests.rs"]
mod dedupe_tests;

/// 双买计划预算竞争 fixture：两股同价 1000（涨停 1100）、各余 100 股
/// （order_size=100）、现金恰够一条腿（约 11.1 万）——预算分类的
/// 优先级决定谁挂出子单（NewOpportunity=2 让位 ExistingPlan=1，
/// 平手按信心倒序）。
fn competing_plans_state() -> GroupState {
    let mut state = GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![GroupAccount::new(120_000, 2)],
        chunk: 8,
        lot: 100,
        config: std::sync::Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_t, _r| TickPlan::default()),
    });
    let account = crate::AccountId(9);
    let chain_params = crate::strategy::BeliefChainParams {
        position_step_bp: 1_000,
        margin: 0.05,
        order_size: 100,
        daily_plan_review: false,
    };
    state.root_projection = Some(std::sync::Arc::new(crate::runtime::world::RootProjection {
        catalog: crate::stock::StockCatalog::from_metas(vec![
            crate::stock::StockMeta::new("600000"),
            crate::stock::StockMeta::new("600001"),
        ])
        .expect("目录构造"),
        initial_company_facts: Arc::new(
            crate::company::CompanyReadFacts::new(
                (0..2)
                    .map(|id| (crate::StockId(id), crate::company::CompanyId(id)))
                    .collect(),
                (0..2)
                    .map(|id| {
                        (
                            crate::company::CompanyId(id),
                            (crate::company::CompanyKind::Industrial, 1_000_000),
                        )
                    })
                    .collect(),
            )
            .expect("fixture 发行人事实合法"),
        ),
        account_ids: vec![account],
        auction_ticks: 2,
        closing_auction_ticks: 3,
        chain_params: vec![Some((chain_params, None))],
        session_seed: 1,
        urgency_policy: crate::plans::UrgencyPolicy::default(),
        max_order_qty_limit: [
            (crate::StockId(0), 1_000_000),
            (crate::StockId(1), 1_000_000),
        ]
        .into_iter()
        .collect(),
        tick_size_cents: [(crate::StockId(0), 1), (crate::StockId(1), 1)]
            .into_iter()
            .collect(),
    }));
    state
        .install_initial_company_facts(Arc::clone(
            &state
                .root_projection
                .as_ref()
                .expect("fixture root 在位")
                .initial_company_facts,
        ))
        .expect("fixture 构造静点安装公司事实");
    state.cur_tick = 1;
    state.cur_round = 0;
    // 计划 A（股 0，信心 3000）与计划 B（股 1，信心 9000）。
    for (stock, confidence) in [(0u32, 3_000u32), (1, 9_000)] {
        state
            .plan_book
            .create(crate::plans::PlanOpen {
                account,
                code: crate::StockId(stock),
                direction: Side::Buy,
                target: crate::plans::PlanTarget::ShareCount(100),
                opinion: crate::plans::PlanOpinion {
                    signal_score_bp: 5_000,
                    source: crate::plans::OpinionSource::Blended,
                },
                confidence_bp: confidence,
                urgency: crate::plans::Urgency::Normal,
                horizon_trading_days: 5,
                created_trading_day: 0,
            })
            .expect("计划创建");
    }
    state
}

fn snapshot_arc() -> std::sync::Arc<TickSnapshot> {
    let stock = |last: i64| super::super::protocol::StockPublic {
        opening_indicative: None,
        daily_active_turnover_cents: 0,
        daily_active_trade_count: 0,
        last_price: last,
        last_close: last,
        best_bid: None,
        best_ask: None,
        max_buy_price: last * 11 / 10,
        daily_upper_limit: last * 11 / 10,
        daily_lower_limit: last * 9 / 10,
        min_sell_price: last * 9 / 10,
        recent_prices: Vec::new(),
        minute_closes: Vec::new(),
        minute_bars: std::sync::Arc::new(Vec::new()),
        daily_bars: Vec::new(),
        daily_active: None,
        daily_total_completed: 0,
        daily_total_traded: 0,
        volume_today: 0,
        order_book_imbalance: 0.0,
        public_cutoff_serial: 0,
        depth_bids: Vec::new(),
        depth_asks: Vec::new(),
    };
    std::sync::Arc::new(TickSnapshot {
        repurchase_eligibility: Default::default(),
        calendar: super::super::calendar_test_support::open_tick(
            1,
            240,
            2,
            0,
            2,
            crate::calendar::CivilDate::from_iso("2026-01-05").unwrap(),
        ),
        // tick 0 < auction_ticks=2 ⇒ 竞价相位（空簿回退 last 价——
        // decide_plan_quote 可 Submit，无需估值条目）。
        tick: 0,
        market_minute: 0,
        civil_date: crate::calendar::CivilDate::from_ymd(2026, 1, 5).expect("日期合法"),
        stocks: std::sync::Arc::new(vec![stock(1_000), stock(1_000)]),
    })
}

fn personal(account: crate::AccountId) -> crate::session::PlanPersonalState {
    let mut rng = crate::session::SplitMix64::new(7);
    let profile = crate::strategy::StrategyProfile::Institution(
        crate::strategy::InstitutionStyle::Balanced,
    );
    let analysis =
        crate::strategy::derive_analysis_profile(&profile, account, &mut rng).unwrap();
    crate::session::PlanPersonalState {
        attention: crate::session::NpcAttentionState {
            information_cadence: crate::session::notices::NpcInformationCadence::Immediate,
            next_information_check: crate::calendar::CivilInstant::new(
                crate::calendar::CivilDate::from_ymd(2026, 1, 5).expect("日期合法"),
                0,
            )
            .expect("午夜有效"),
            base_probability: 1.0,
            next_attention_candidate_tick: 0,
            discovery_rng_state: None,
            rng_state: 1,
        },
        watchlist: crate::experience::PersonalWatchlist::new(),
        price_memory: crate::experience::PersonalPriceMemory::default(),
        history_reads: crate::experience::PersonalHistoryReadLedger::default(),
        information: crate::information::NpcInformationState::new(account),
        belief: crate::strategy::BeliefBook::new(account, profile, analysis, &mut rng),
    }
}

fn intraday_fixture(last: i64) -> (GroupState, Arc<TickSnapshot>) {
    let mut state = competing_plans_state();
    let mut snapshot = snapshot_arc();
    let input = Arc::make_mut(&mut snapshot);
    input.tick = 12;
    input.calendar =
        super::super::calendar_test_support::open_tick(12, 240, 2, 0, 2, input.civil_date);
    let stock = &mut Arc::make_mut(&mut input.stocks)[0];
    stock.last_price = last;
    stock.daily_active_trade_count = 1;
    stock.best_bid = Some(last - 1);
    stock.best_ask = Some(last + 1);
    let acct = Arc::make_mut(&mut state.accounts[0]);
    acct.cash = 100_000_000;
    acct.shares[0] = 100_000;
    acct.invested_cents[0] = 100_000_000;
    let owner = personal(crate::AccountId(9));
    state.belief_states = vec![Some(crate::runtime::world::BeliefParticipantSnapshot {
        watchlist: owner.watchlist,
        price_memory: owner.price_memory,
        information: owner.information,
        belief: owner.belief,
        attention: owner.attention,
        history_reads: owner.history_reads,
        retail_experience: None,
    })];
    state.snapshot = Some(Arc::clone(&snapshot));
    (state, snapshot)
}

#[test]
fn paused_buy_withdrawal_keeps_child_until_cancellation_is_possible() {
    use crate::plans::{PauseReason, PlanEvent, PlanRevision, PlanStatus, RevisionReason};
    let account = crate::AccountId(9);
    let code = crate::StockId(0);
    let child = crate::OrderId(42);
    let owner = personal(account);
    let (mut state, continuous) = intraday_fixture(1000);
    intraday_plan(&mut state, Side::Buy, 3000, crate::plans::Urgency::Normal);
    let id = state
        .plan_book
        .active_investor_plan(account, &code)
        .unwrap()
        .plan_id();
    let projection = state.root_projection.clone().unwrap();
    let quote = |state: &mut GroupState, snapshot: &Arc<TickSnapshot>| {
        state.snapshot = Some(Arc::clone(snapshot));
        state
            .chain_quote_children(
                0,
                account,
                &projection,
                &owner,
                snapshot,
                &super::super::decision::build_market_view(snapshot),
                &[id],
            )
            .unwrap()
    };
    let auction = snapshot_arc();
    assert_eq!(quote(&mut state, &auction).0.len(), 1);
    assert!(state
        .plan_book
        .record_child_submitted(account, &code, Side::Buy, child, 100, 0)
        .unwrap());
    state
        .child_in_flight
        .get_mut(&(account, code))
        .unwrap()
        .order_id = Some(child);
    state
        .plan_book
        .apply(
            id,
            PlanEvent::Paused {
                reason: PauseReason::RiskPressure,
                trading_day: 0,
            },
        )
        .unwrap();
    // 弱负信号触发同向修订。复审保留不可撤子单，接下来的报价必须同样等待。
    state
        .plan_book
        .apply(
            id,
            PlanEvent::Revised {
                revision: PlanRevision {
                    reason: RevisionReason::SignalShift,
                    trading_day: 0,
                    direction: Side::Buy,
                    target: crate::plans::PlanTarget::ShareCount(100),
                    opinion: crate::plans::PlanOpinion {
                        signal_score_bp: -1,
                        source: crate::plans::OpinionSource::Blended,
                    },
                    confidence_bp: 3000,
                    urgency: crate::plans::Urgency::Normal,
                    below_filled_rationale: None,
                },
            },
        )
        .unwrap();
    let (ops, cancels) = quote(&mut state, &auction);
    assert!(ops.is_empty() && cancels.is_empty());
    let plan = state.plan_book.plan(id).unwrap();
    assert_eq!(plan.active_child_order_id(), Some(child));
    assert!(matches!(plan.status(), PlanStatus::Paused { .. }));
    assert!(state
        .plan_book
        .record_child_fill(account, &code, Side::Buy, child, 40, 0)
        .unwrap());
    let (ops, cancels) = quote(&mut state, &continuous);
    assert!(ops.is_empty());
    assert_eq!(cancels, vec![(0, 0, 42)]);
    let plan = state.plan_book.plan(id).unwrap();
    assert_eq!(plan.filled_qty(), 40);
    assert!(matches!(plan.status(), PlanStatus::Terminated { .. }));
}

#[test]
fn institution_review_cancellation_uses_the_matching_phase_at_both_edges() {
    use crate::session::PlanReviewHost;
    let (mut state, template) = intraday_fixture(1000);
    state.ticks_per_day = 255;
    let projection = Arc::get_mut(state.root_projection.as_mut().unwrap()).unwrap();
    projection.auction_ticks = 15;
    projection.closing_auction_ticks = 3;
    for (daily_tick, expected) in [(15, false), (16, true), (252, true), (253, false)] {
        let mut snapshot = (*template).clone();
        state.cur_tick = 255 + daily_tick;
        snapshot.tick = state.cur_tick;
        snapshot.calendar = super::super::calendar_test_support::open_tick(
            state.cur_tick,
            255,
            15,
            3,
            2,
            snapshot.civil_date,
        );
        state.snapshot = Some(Arc::new(snapshot.clone()));
        let account = crate::AccountId(9);
        let person = personal(account);
        let host = GroupReviewHost {
            state: &state,
            local: 0,
            _account: account,
            market: super::super::decision::build_market_view(&snapshot),
            belief: &person.belief,
            information: &person.information,
            minutes_by_code: Default::default(),
            moment: crate::experience::ExperienceMoment {
                civil_date: snapshot.civil_date,
                trading_day: 1,
                market_minute: 240,
            },
        };
        assert_eq!(host.child_cancellable_now(), expected, "第 {daily_tick} 拍");
    }
}

#[test]
fn intraday_paused_plan_cannot_buy_the_dip_or_post_bids() {
    for last in [980, 1000, 1020] {
        let (mut state, snapshot) = intraday_fixture(last);
        let plan = state
            .plan_book
            .active_investor_plan(crate::AccountId(9), &crate::StockId(0))
            .unwrap();
        let id = plan.plan_id();
        let collect = |state: &GroupState| {
            (12..76)
                .flat_map(|tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let before = collect(&state);
        if last <= 1000 {
            assert!(before.iter().any(|op| op.side == Side::Buy));
        }
        state
            .plan_book
            .apply(
                id,
                crate::plans::PlanEvent::Paused {
                    reason: crate::plans::PauseReason::IntradayDropAcceleration,
                    trading_day: 0,
                },
            )
            .unwrap();
        let after = collect(&state);
        assert!(after.iter().all(|op| op.side == Side::Sell));
        if last >= 1000 {
            assert!(after.iter().any(|op| op.side == Side::Sell));
        }
    }
}

#[test]
fn intraday_individual_loss_response_observes_true_cost() {
    use crate::strategy::{InstitutionExperiencePolicy, InstitutionLossResponse};
    let (mut state, snapshot) = intraday_fixture(930);
    state.plan_book = crate::plans::PlanBook::default();
    let buys = |state: &GroupState| {
        state
            .emit_institution_intraday_t0_ops(0, 12, &snapshot, &[])
            .unwrap()
            .iter()
            .any(|op| op.side == Side::Buy)
    };
    assert!(buys(&state), "HoldOrAdd 仍可独立回补");
    state.belief_states[0]
        .as_mut()
        .unwrap()
        .belief
        .set_institution_policy(
            InstitutionExperiencePolicy::new(
                1,
                InstitutionLossResponse::PauseAndReview,
                700,
                1500,
                2000,
                1000,
                3,
                500,
            )
            .unwrap(),
        );
    assert!(!buys(&state), "本人亏损到门槛时，底仓交易也须暂停买入");
    let acct = Arc::make_mut(&mut state.accounts[0]);
    acct.shares[0] = 50_000;
    acct.pending_sell_qty[0] = 50_000;
    acct.invested_cents[0] = 95_000_000;
    assert!(buys(&state), "挂卖余量仍属本人，成本 950 分而非 1900 分");
    let belief = &mut state.belief_states[0].as_mut().unwrap().belief;
    belief.experience_mut().peak_equity = Some(Money::from_cents(100_000_000));
    belief
        .observe_institution_account_risk(
            Money::from_cents(75_000_000),
            crate::experience::ExperienceMoment {
                civil_date: snapshot.civil_date,
                trading_day: 0,
                market_minute: 0,
            },
        )
        .unwrap();
    assert!(!buys(&state), "无需活动计划也须尊重账户风险暂停");
}

#[test]
fn intraday_draws_are_personal_and_replayable() {
    let (mut state, snapshot) = intraday_fixture(1020);
    state.plan_book = crate::plans::PlanBook::default();
    let orders = |state: &GroupState| {
        (12..44)
            .flat_map(|tick| {
                state
                    .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let first = orders(&state);
    assert_eq!(first, orders(&state));
    Arc::get_mut(state.root_projection.as_mut().unwrap())
        .unwrap()
        .session_seed += 1;
    let second = orders(&state);
    assert_ne!(first, second, "不同局的随机流不能只看组内编号");
    let id = crate::AccountId(10);
    Arc::get_mut(state.root_projection.as_mut().unwrap())
        .unwrap()
        .account_ids[0] = id;
    state.belief_states[0].as_mut().unwrap().belief = personal(id).belief;
    assert_ne!(second, orders(&state), "不同组的同一 local 也不能共用抽样");
}

#[test]
fn intraday_overnight_outlook_defers_discretionary_sales_but_not_urgent_selling() {
    let (mut state, mut snapshot) = intraday_fixture(1050);
    state.plan_book = crate::plans::PlanBook::default();
    let quote = |state: &mut GroupState, snapshot: &Arc<TickSnapshot>| {
        state.snapshot = Some(Arc::clone(snapshot));
        state
            .emit_institution_intraday_t0_ops(0, 12, snapshot, &[])
            .unwrap()
            .iter()
            .any(|op| op.stock == 0 && op.side == Side::Sell)
    };

    // 同价、同一买一量、未涨停。卖方撤走大半后，延续上涨的预期才值得放弃高抛。
    let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
    stock.depth_bids = vec![(1049, 90_000)];
    stock.depth_asks = vec![(1051, 90_000)];
    stock.order_book_imbalance = 0.0;
    assert!(quote(&mut state, &snapshot));
    let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
    stock.depth_asks = vec![(1051, 10_000)];
    stock.order_book_imbalance = 0.8;
    assert!(!quote(&mut state, &snapshot));
    intraday_plan(&mut state, Side::Sell, 3000, crate::plans::Urgency::Urgent);
    assert!(quote(&mut state, &snapshot));
}

#[test]
fn intraday_rebound_only_reprices_an_available_slice_at_a_nearby_bid() {
    let active = |bid: i64, depth: u64, frozen: u64, bought: i64| {
        let (mut state, mut snapshot) = intraday_fixture(1008);
        state.plan_book = crate::plans::PlanBook::default();
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.best_bid = Some(bid);
        stock.depth_bids = vec![(bid, depth)];
        state.snapshot = Some(Arc::clone(&snapshot));
        Arc::make_mut(&mut state.accounts[0]).frozen_today[0] = frozen;
        state.belief_states[0]
            .as_mut()
            .unwrap()
            .belief
            .experience_mut()
            .stocks
            .insert(
                crate::StockId(0),
                crate::experience::RetailStockExperience {
                    entry_reference_price: Some(Money::from_cents(1000)),
                    last_buy_price: Some(Money::from_cents(bought)),
                    last_buy_order_id: Some(42),
                    ..Default::default()
                },
            );
        (12..76)
            .filter(|&tick| {
                state
                    .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                    .unwrap()
                    .iter()
                    .any(|op| {
                        op.stock == 0
                            && op.side == Side::Sell
                            && matches!(op.routed, RoutedPrice::Fixed(p) if p == bid)
                            && op.qty < 100_000
                    })
            })
            .count()
    };
    assert!((1..64).contains(&active(1007, 100_000, 5_000, 950)));
    assert_eq!(active(1007, 100_000, 100_000, 950), 0);
    assert_eq!(active(1007, 100_000, 5_000, 1000), 0);
    assert_eq!(active(1007, 100, 5_000, 950), 0);
    assert_eq!(active(990, 100_000, 5_000, 950), 0);
}

#[test]
fn intraday_sale_waits_more_often_when_visible_best_bid_is_thin() {
    let (mut state, snapshot) = intraday_fixture(1020);
    state.plan_book = crate::plans::PlanBook::default();
    let mut sales = |bids: Vec<(i64, u64)>| {
        let mut input = (*snapshot).clone();
        Arc::make_mut(&mut input.stocks)[0].depth_bids = bids;
        state.snapshot = Some(Arc::new(input.clone()));
        (12..140)
            .map(|tick| {
                let ops = state
                    .emit_institution_intraday_t0_ops(0, tick, &input, &[])
                    .unwrap();
                let [sale] = ops.as_slice() else {
                    panic!("高抛底仓时应产生一笔卖单");
                };
                assert_eq!((sale.stock, sale.side), (0, Side::Sell));
                let RoutedPrice::Fixed(price) = sale.routed else {
                    panic!("底仓卖单须有固定限价");
                };
                assert!(price == 1019 || price >= 1021);
                (sale.qty, price == 1019)
            })
            .collect::<Vec<_>>()
    };
    // 同一账户、同一拍、同样的拟卖量，只改变买一承接量。深档不能替代买一。
    let thin = sales(vec![(1019, 100), (1018, 100_000)]);
    let thick = sales(vec![(1019, 100_000), (1018, 100_000)]);
    assert!(thin
        .iter()
        .zip(&thick)
        .all(|(&(q, a), &(r, b))| q == r && (!a || b)));
    assert!(thin.iter().zip(&thick).any(|(&(_, a), &(_, b))| !a && b));
    assert_eq!(sales(vec![(1018, 100)]), sales(Vec::new()));
}

#[test]
fn intraday_plan_confidence_reduces_opposite_aggression_without_banning_sales() {
    let (mut state, snapshot) = intraday_fixture(1020);
    let orders = |state: &GroupState| {
        (12..140)
            .flat_map(|tick| {
                state
                    .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let planned = orders(&state);
    state.plan_book = crate::plans::PlanBook::default();
    let free = orders(&state);
    let crosses = |ops: &[PendingOp]| {
        ops.iter()
            .filter(|op| op.routed == RoutedPrice::Fixed(1019))
            .count()
    };
    assert!(crosses(&planned) > 0);
    assert!(crosses(&planned) < crosses(&free));
    assert_eq!(planned.len(), free.len());
    assert!(planned.iter().all(|op| op.side == Side::Sell));
}

fn intraday_plan(
    state: &mut GroupState,
    direction: Side,
    confidence_bp: u32,
    urgency: crate::plans::Urgency,
) {
    state.plan_book = crate::plans::PlanBook::default();
    state
        .plan_book
        .create(crate::plans::PlanOpen {
            account: crate::AccountId(9),
            code: crate::StockId(0),
            direction,
            target: crate::plans::PlanTarget::ShareCount(100),
            opinion: crate::plans::PlanOpinion {
                signal_score_bp: if direction == Side::Buy { 5000 } else { -5000 },
                source: crate::plans::OpinionSource::Blended,
            },
            confidence_bp,
            urgency,
            horizon_trading_days: if urgency == crate::plans::Urgency::Urgent {
                1
            } else {
                5
            },
            created_trading_day: 0,
        })
        .unwrap();
}

#[test]
fn intraday_urgent_plan_does_not_place_counter_orders() {
    for direction in [Side::Buy, Side::Sell] {
        for last in [980, 1000, 1020] {
            let (mut state, snapshot) = intraday_fixture(last);
            intraday_plan(&mut state, direction, 3000, crate::plans::Urgency::Urgent);
            let orders: Vec<_> = (12..44)
                .flat_map(|tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                        .unwrap()
                })
                .collect();
            assert!(
                orders.iter().all(|op| op.side == direction),
                "紧迫计划不能被反向底仓单抵消"
            );
            if last == 1000 {
                assert!(!orders.is_empty(), "同向挂单仍可申报");
            }
        }
    }
}

#[test]
fn intraday_personal_pause_survives_until_review_and_real_buy_blocks_reentry() {
    let (mut state, snapshot) = intraday_fixture(930);
    state.plan_book = crate::plans::PlanBook::default();
    let buys = |state: &GroupState| {
        state
            .emit_institution_intraday_t0_ops(0, 12, &snapshot, &[])
            .unwrap()
            .iter()
            .any(|op| op.side == Side::Buy)
    };
    let belief = &mut state.belief_states[0].as_mut().unwrap().belief;
    belief.experience_mut().peak_equity = Some(Money::from_cents(100_000_000));
    // Balanced 默认暂停门槛 2400bp，恢复门槛 1200bp。
    for (equity, resumed) in [(75_000_000, false), (85_000_000, false), (89_000_000, true)] {
        state.belief_states[0]
            .as_mut()
            .unwrap()
            .belief
            .observe_institution_account_risk(
                Money::from_cents(equity),
                crate::experience::ExperienceMoment {
                    civil_date: snapshot.civil_date,
                    trading_day: 0,
                    market_minute: 0,
                },
            )
            .unwrap();
        assert_eq!(buys(&state), resumed);
        assert_eq!(buys(&state), resumed, "底仓报价本身不能重置暂停记忆");
    }
    state.belief_states[0]
        .as_mut()
        .unwrap()
        .belief
        .experience_mut()
        .stocks
        .insert(
            crate::StockId(0),
            crate::experience::RetailStockExperience {
                last_buy_price: Some(Money::from_cents(1000)),
                last_buy_order_id: Some(42),
                ..Default::default()
            },
        );
    assert!(
        !buys(&state),
        "真实买入后超过个人不利选择门槛，不能继续回补"
    );
}

#[test]
fn intraday_passive_quotes_never_cross_one_sided_books() {
    for (last, direction) in [
        (1020, Side::Buy),
        (980, Side::Sell),
        (1000, Side::Buy),
        (1000, Side::Sell),
    ] {
        let (mut state, snapshot) = intraday_fixture(last);
        intraday_plan(&mut state, direction, 10_000, crate::plans::Urgency::Normal);
        let mut snapshot = (*snapshot).clone();
        let view = &mut Arc::make_mut(&mut snapshot.stocks)[0];
        view.best_bid = (direction == Side::Buy).then_some(last);
        view.best_ask = (direction == Side::Sell).then_some(last);
        state.snapshot = Some(Arc::new(snapshot.clone()));
        let orders: Vec<_> = (12..140)
            .flat_map(|tick| {
                state
                    .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                    .unwrap()
            })
            .filter(|op| op.side != direction)
            .collect();
        assert!(!orders.is_empty(), "存在合法等待空间");
        assert!(
            orders.iter().all(|op| match (op.side, op.routed) {
                (Side::Sell, RoutedPrice::Fixed(price)) => price > last,
                (Side::Buy, RoutedPrice::Fixed(price)) => price < last,
                _ => false,
            }),
            "被动报价不能吃掉对手挂单"
        );
    }
}

#[test]
fn intraday_first_trade_opportunity_does_not_replace_personal_risk_or_working_orders() {
    for (bid, ask, side, price) in [(1006, 1008, Side::Sell, 1006), (992, 994, Side::Buy, 994)] {
        let (mut state, mut snapshot) = intraday_fixture(1000);
        state.plan_book = crate::plans::PlanBook::default();
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.daily_active_trade_count = 0;
        stock.best_bid = Some(bid);
        stock.best_ask = Some(ask);
        stock.recent_prices.clear();
        state.snapshot = Some(Arc::clone(&snapshot));
        let count = |state: &GroupState| {
            (12..140)
                .flat_map(|tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                        .unwrap()
                })
                .filter(|op| {
                    op.stock == 0 && op.side == side && op.routed == RoutedPrice::Fixed(price)
                })
                .count()
        };
        let active = count(&state);
        assert!((1..128).contains(&active), "主动意愿仍由个人抽样决定");
        Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
        assert_eq!(count(&state), 0, "无法排除本人挂单时不据此主动成交");
        Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 0;
        let opposite = if side == Side::Buy { Side::Sell } else { Side::Buy };
        intraday_plan(&mut state, opposite, 3000, crate::plans::Urgency::Urgent);
        assert_eq!(count(&state), 0, "不能冲抵紧迫母单");
        assert_eq!(snapshot.stocks[0].observation_price(), 1000);
    }
}

#[test]
fn intraday_one_sided_waiting_price_respects_the_opposite_quote_and_own_limit() {
    for (side, opposite, range) in [
        (Side::Buy, 984, 980..=983),
        (Side::Sell, 1016, 1017..=1020),
        (Side::Buy, 1020, 997..=1000),
        (Side::Sell, 980, 1000..=1003),
    ] {
        let (mut state, mut snapshot) = intraday_fixture(1000);
        state.plan_book = crate::plans::PlanBook::default();
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.daily_active_trade_count = 0;
        stock.best_bid = (side == Side::Sell).then_some(opposite);
        stock.best_ask = (side == Side::Buy).then_some(opposite);
        state.snapshot = Some(Arc::clone(&snapshot));
        let orders: Vec<_> = (12..140)
            .flat_map(|tick| {
                state
                    .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                    .unwrap()
            })
            .filter(|op| op.side == side && op.stock == 0)
            .collect();
        assert!(
            !orders.is_empty(),
            "{side:?} 对手价 {opposite} 存在等待空间"
        );
        assert!(orders.iter().all(|op| {
            matches!(op.routed, RoutedPrice::Fixed(price) if range.contains(&price))
        }));
    }
}

#[test]
fn intraday_no_trade_uses_adjusted_reference_and_avoids_self_cross() {
    let (mut state, snapshot) = intraday_fixture(1000);
    let mut input = (*snapshot).clone();
    let stock = &mut Arc::make_mut(&mut input.stocks)[0];
    stock.daily_active_trade_count = 0;
    stock.best_bid = None;
    stock.best_ask = None;
    let quotes = |state: &GroupState, snap: &TickSnapshot| {
        (12..140)
            .map(|tick| {
                state
                    .emit_institution_intraday_t0_ops(0, tick, snap, &[])
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    state.snapshot = Some(Arc::new(input.clone()));
    let reference = quotes(&state, &input);
    Arc::make_mut(&mut input.stocks)[0].last_price = 930;
    state.snapshot = Some(Arc::new(input.clone()));
    assert!(
        reference == quotes(&state, &input),
        "未成交时，原始成交价变化不得影响底仓报价"
    );
    assert!(reference.iter().any(|row| row.len() == 2));
    for row in reference {
        if let [ask, bid] = row.as_slice() {
            assert_eq!((ask.side, bid.side), (Side::Sell, Side::Buy));
            assert!(
                matches!((ask.routed, bid.routed), (RoutedPrice::Fixed(a), RoutedPrice::Fixed(b)) if a > b)
            );
        }
    }
}

#[test]
fn personal_attention_keeps_pending_sales_and_rng_cadence() {
    let mut market = super::super::decision::build_market_view(&snapshot_arc());
    market.stocks.get_mut(&crate::StockId(1)).unwrap().relative_volume = 3.0;
    let signals = crate::session::AttentionSignals::new(&market);
    let mut account = GroupAccount::new(10_000, 2);
    let public = account.attention_signal(&signals, None);
    account.shares[1] = 200;
    let held = account.attention_signal(&signals, None);
    assert!(held > public);
    account.shares[1] = 0;
    account.pending_sell_qty[1] = 200;
    assert_eq!(account.attention_signal(&signals, None), held);
    let mut changed = false;
    for seed in 0..64 {
        let mut a = NpcProfile {
            strategy: crate::strategy::StrategyData::retail(1.0, 100, 0.5),
            seed,
            next_due: 1,
            attention_base: 0.1,
            retail_style: None,
        };
        let mut b = a.clone();
        let sees_public = super::super::decision::evaluate_attention(&mut a, public, 1).0;
        let sees_held = super::super::decision::evaluate_attention(&mut b, held, 1).0;
        assert_eq!((a.seed, a.next_due), (b.seed, b.next_due));
        assert!(!sees_public || sees_held);
        changed |= sees_public != sees_held;
    }
    assert!(changed, "同一候选抽样下，持仓异动应能提高本人接受概率");
}

#[test]
fn external_pending_sell_reaches_root_personal_observation() {
    let id = crate::AccountId(9);
    for (shares, pending, expected_equity, expected_cost) in [
        (60, 140, 210_000, 1_500),
        (0, 200, 210_000, 1_500),
        (0, 60, 70_000, 5_000),
    ] {
        let mut account = GroupAccount::new(10_000, 2);
        account.shares[0] = shares;
        account.pending_sell_qty[0] = pending;
        account.invested_cents[0] = 300_000;
        account.ever_held[0] = true;
        let snapshot = snapshot_arc();
        let projection = crate::runtime::information_fixture::projection(vec![id]);
        let library = Arc::new(crate::information::PublicLibrary::default());
        let context = build_root_read_context(
            &[Arc::new(account)],
            0,
            id,
            &projection.initial_company_facts,
            &library,
            &crate::plans::PlanBook::default(),
            snapshot.tick,
            240,
            &snapshot,
            Arc::new(
                (0..2)
                    .map(|stock| {
                        (crate::StockId(stock),
                crate::observation::information_clock::InformationTradingAnchor::TradingDay { ordinal: 0 })
                    })
                    .collect(),
            ),
        );
        let observation = crate::session::DecisionChainObservation {
            market: super::super::decision::build_market_view(&snapshot),
            paths: Default::default(),
            technical: Default::default(),
            now: snapshot.calendar.observation_instant_after(),
            exposed: Default::default(),
        };
        let (_, result, _, _) = crate::session::InstitutionDecisionRoot::new(id, personal(id))
            .observe(&context, &observation);
        let experience = result.belief.experience();
        assert_eq!(
            experience.peak_equity,
            Some(crate::Money::from_cents(expected_equity))
        );
        assert_eq!(
            experience.stocks[&crate::StockId(0)].entry_reference_price,
            Some(crate::Money::from_cents(expected_cost))
        );
        assert!(experience.feedback.stocks.contains_key(&crate::StockId(0)));
    }
}

#[test]
fn normal_sale_weighs_the_cost_of_crossing_a_distant_bid() {
    use crate::plans::Urgency::{Normal, Patient, Urgent};
    let account = crate::AccountId(9);
    // 观察价 1000，普通计划只愿将复核幅度中与本人减仓信心对应的部分让给对手。
    for (urgency, confidence, bid, ask, floor, expected) in [
        (Normal, 8000, 930, 1001, 900, 984),
        (Normal, 5000, 930, 1001, 900, 990),
        (Normal, 8000, 930, 1001, 995, 995),
        (Normal, 8000, 930, 931, 900, 930),
        (Normal, 8000, 990, 1001, 900, 990),
        (Patient, 8000, 930, 1001, 900, 1001),
        (Urgent, 8000, 930, 1001, 900, 900),
    ] {
        let (mut state, mut snapshot) = intraday_fixture(1000);
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.best_bid = Some(bid);
        stock.best_ask = Some(ask);
        stock.min_sell_price = floor;
        stock.depth_bids = vec![(bid, 400)];
        intraday_plan(&mut state, Side::Sell, confidence, urgency);
        let projection = state.root_projection.clone().unwrap();
        let (ops, _) = state
            .chain_quote_children(
                0,
                account,
                &projection,
                &personal(account),
                &snapshot,
                &super::super::decision::build_market_view(&snapshot),
                &[],
            )
            .unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].1.routed, RoutedPrice::Fixed(expected));
    }
}

#[test]
fn normal_sale_sizes_against_executable_bid_not_deeper_levels() {
    use crate::plans::Urgency::{Normal, Patient, Urgent};
    let account = crate::AccountId(9);
    for (urgency, first, best, floor, quote, expected) in [
        (Normal, 999, 400, 900, 999, 200),
        (Normal, 999, 50, 900, 999, 100),
        (Normal, 999, 8_000, 900, 999, 2_000),
        (Urgent, 999, 400, 900, 900, 4_000),
        (Patient, 999, 400, 900, 1001, 1_000),
        // 保护价高于买一时是被动卖单，买一以下的深度也不能冒充买一。
        (Normal, 999, 400, 1000, 1000, 2_000),
        (Normal, 998, 400, 900, 999, 2_000),
    ] {
        let (mut state, mut snapshot) = intraday_fixture(1000);
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.min_sell_price = floor;
        stock.depth_bids = vec![(first, best), (first - 1, 20_000)];
        let projection = state.root_projection.as_mut().unwrap();
        Arc::get_mut(projection).unwrap().chain_params[0]
            .as_mut()
            .unwrap()
            .0
            .order_size = 4_000;
        let projection = Arc::clone(projection);
        state.plan_book = crate::plans::PlanBook::default();
        let id = state
            .plan_book
            .create(crate::plans::PlanOpen {
                account,
                code: crate::StockId(0),
                direction: Side::Sell,
                target: crate::plans::PlanTarget::ShareCount(10_000),
                opinion: crate::plans::PlanOpinion {
                    signal_score_bp: -5_000,
                    source: crate::plans::OpinionSource::Blended,
                },
                confidence_bp: 8_000,
                urgency,
                horizon_trading_days: 1,
                created_trading_day: 0,
            })
            .unwrap();
        let (ops, _) = state
            .chain_quote_children(
                0,
                account,
                &projection,
                &personal(account),
                &snapshot,
                &super::super::decision::build_market_view(&snapshot),
                &[id],
            )
            .unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].1.routed, RoutedPrice::Fixed(quote));
        assert_eq!(ops[0].1.qty, expected, "{urgency:?} 首档 {first} 保护价 {floor}");
    }
}

#[test]
fn deadline_slice_group_only_restricts_due_multiday_children() {
    let account = crate::AccountId(9);
    for (side, horizon, peak, expected) in [
        (Side::Buy, 1, None, 1100),
        (Side::Buy, 2, None, 1002),
        (Side::Buy, 5, None, 1100),
        // 现金 120000 分，100 股市值 100000 分。回撤恰达 20% 后优先执行风险减仓。
        (Side::Sell, 2, Some(220_000), 998),
        (Side::Sell, 2, Some(275_000), 900),
    ] {
        let mut state = competing_plans_state();
        state.plan_book = crate::plans::PlanBook::default();
        let mut owner = personal(account);
        if let Some(peak) = peak {
            let holdings = Arc::make_mut(&mut state.accounts[0]);
            holdings.shares[0] = 100;
            holdings.invested_cents[0] = 100_000;
            owner.belief.experience_mut().observe_equity(crate::Money::from_cents(peak)).unwrap();
        }
        let id = state.plan_book.create(crate::plans::PlanOpen {
            account,
            code: crate::StockId(0),
            direction: side,
            target: crate::plans::PlanTarget::ShareCount(100),
            opinion: crate::plans::PlanOpinion {
                signal_score_bp: if side == Side::Buy { 5_000 } else { -5_000 },
                source: crate::plans::OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: crate::plans::Urgency::Urgent,
            horizon_trading_days: horizon,
            created_trading_day: 0,
        }).unwrap();
        let mut snapshot = snapshot_arc();
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.best_ask = Some(1002);
        stock.best_bid = Some(998);
        let projection = state.root_projection.clone().unwrap();
        let (ops, _) = state.chain_quote_children(
            0, account, &projection, &owner, &snapshot,
            &super::super::decision::build_market_view(&snapshot), &[id],
        ).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].1.routed, RoutedPrice::Fixed(expected), "期限 {horizon}");
    }
}

// Sol 二审修复集 1：existing_before 成员在现金受限时优先获预算——
// 同轮新开（不在集合内）=NewOpportunity 让位；若同轮新开被错误归入
// existing（修复前调用点的实际行为——采集点在开仓循环之后），平手
// 按信心倒序，高信心新计划抢走既有计划的预算。固化"分类→优先级→
// 资金→挂出股"的可观察链（调用点采集时点见 run_chain_decision 注记）。
#[test]
fn sol1_quote_classification_prefers_pre_existing_under_budget_constraint() {
    let account = crate::AccountId(9);
    let snapshot = snapshot_arc();
    // 正确输入：existing=[A]（B=同轮新开不在集合内）。
    let mut correct = competing_plans_state();
    let projection = correct.root_projection.clone().expect("投影在");
    let a = correct
        .plan_book
        .active_investor_plan(account, &crate::StockId(0))
        .expect("计划 A")
        .plan_id();
    let (ops, _) = correct
        .chain_quote_children(
            0, account, &projection, &personal(account), &snapshot,
            &super::super::decision::build_market_view(&snapshot), &[a],
        )
        .expect("报价");
    assert!(
        !ops.is_empty() && ops.iter().all(|(_, op)| op.stock == 0),
        "现金受限时既有计划（ExistingPlan 优先级 1）获预算挂出；NewOpportunity 让位（实际挂出 {:?}）",
        ops.iter().map(|(_, op)| op.stock).collect::<Vec<_>>()
    );
    // 错误输入（修复前行为）：existing=[A,B]——同轮新开 B 同类平手，
    // 信心 9000>3000 抢先获预算 → 股 1 挂出、股 0 无子单。
    let mut buggy = competing_plans_state();
    let b = buggy
        .plan_book
        .active_investor_plan(account, &crate::StockId(1))
        .expect("计划 B")
        .plan_id();
    let (ops, _) = buggy
        .chain_quote_children(
            0,
            account,
            &projection,
            &personal(account),
            &snapshot,
            &super::super::decision::build_market_view(&snapshot),
            &[a, b],
        )
        .expect("报价");
    assert!(
        !ops.is_empty() && ops.iter().all(|(_, op)| op.stock == 1),
        "同轮新开被归入 existing 时信心序抢占预算（NewOpportunity 不可达的旧形态——股 1 挂出 {:?}）",
        ops.iter().map(|(_, op)| op.stock).collect::<Vec<_>>()
    );
}

#[test]
fn plan_withdraws_only_its_own_crossing_quotes_before_selling() {
    let account = crate::AccountId(9);
    let (mut state, snapshot) = intraday_fixture(1000);
    intraday_plan(&mut state, Side::Sell, 8000, crate::plans::Urgency::Normal);
    let projection = state.root_projection.clone().unwrap();
    let quote = |state: &mut GroupState| {
        state
            .chain_quote_children(
                0,
                account,
                &projection,
                &personal(account),
                &snapshot,
                &super::super::decision::build_market_view(&snapshot),
                &[],
            )
            .unwrap()
    };
    let before = state.state_hash();
    state.note_quote(0, 0, 11, Side::Buy, 999);
    state.note_quote(0, 0, 12, Side::Buy, 998);
    state.note_quote(0, 0, 13, Side::Sell, 1001);
    let (ops, cancels) = quote(&mut state);
    assert!(ops.is_empty());
    assert_eq!(cancels, vec![(0, 0, 11)]);
    assert!(state.child_in_flight.is_empty());
    state.rollback();
    assert_eq!(before, state.state_hash());
    assert_eq!(quote(&mut state).0.len(), 1);
}

#[test]
fn own_limits_are_local_and_survive_rollback_of_close() {
    let (mut state, _) = intraday_fixture(1000);
    state.note_quote(0, 1, 1 << 32 | 18, Side::Sell, 1001);
    state.undo.clear();
    let before = state.state_hash();
    assert!(state.crossing(0, 0, Side::Buy, 1002).next().is_none());
    assert!(state.crossing(1, 1, Side::Buy, 1002).next().is_none());
    assert!(state.crossing(0, 1, Side::Buy, 1000).next().is_none());
    assert_eq!(state.crossing(0, 1, Side::Buy, 1001).next(), Some(18));
    state.release_child_ticket(1, 0, 1 << 32 | 18).unwrap();
    assert!(state.crossing(0, 1, Side::Buy, 1001).next().is_none());
    state.rollback();
    assert_eq!(before, state.state_hash());
    assert_eq!(state.crossing(0, 1, Side::Buy, 1001).next(), Some(18));
}

#[test]
fn closing_auction_waits_for_crossing_seed_without_cancelling() {
    let account = crate::AccountId(9);
    let (mut state, mut snapshot) = intraday_fixture(1000);
    intraday_plan(&mut state, Side::Sell, 8000, crate::plans::Urgency::Normal);
    let input = Arc::make_mut(&mut snapshot);
    input.tick = 253;
    input.calendar =
        super::super::calendar_test_support::open_tick(253, 255, 15, 3, 2, input.civil_date);
    state.snapshot = Some(snapshot.clone());
    state.seed_own_quote(0, 0, 17, Side::Buy, 1000);
    let projection = state.root_projection.clone().unwrap();
    let (ops, cancels) = state
        .chain_quote_children(
            0,
            account,
            &projection,
            &personal(account),
            &snapshot,
            &super::super::decision::build_market_view(&snapshot),
            &[],
        )
        .unwrap();
    assert!(ops.is_empty() && cancels.is_empty());
    assert_eq!(state.crossing(0, 0, Side::Sell, 999).next(), Some(17));
}

#[test]
fn same_round_rest_and_close_leaves_no_conflict_or_rollback_residue() {
    let (mut state, _) = intraday_fixture(1000);
    let before = state.state_hash();
    state.note_quote(0, 0, 9, Side::Buy, 1001);
    state.release_child_ticket(0, 0, 9).unwrap();
    assert_eq!(before, state.state_hash());
    state.rollback();
    assert_eq!(before, state.state_hash());
}

#[test]
fn rejected_self_cross_does_not_reduce_another_stocks_intraday_budget() {
    let (mut state, mut snapshot) = intraday_fixture(980);
    let stocks = Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks);
    stocks[1] = stocks[0].clone();
    let account = Arc::make_mut(&mut state.accounts[0]);
    account.cash = 2_500_000;
    account.shares[1] = 100_000;
    account.invested_cents[1] = 100_000_000;
    state.snapshot = Some(snapshot.clone());
    // 两股各自能申买一手，若先扣了第一股的试算金额，第二股就不足一手。
    let orders = |state: &GroupState, tick| {
        state.emit_institution_intraday_t0_ops(0, tick, &snapshot, &[]).unwrap()
    };
    let tick = (12..100).find(|&tick| {
        let ops = orders(&state, tick);
        ops.iter().any(|op| op.stock == 0 && op.routed == RoutedPrice::Fixed(981))
    }).expect("存在主动低吸意愿");
    assert!(!orders(&state, tick).iter().any(|op| op.stock == 1));
    state.seed_own_quote(0, 0, 11, Side::Sell, 981);
    let ops = orders(&state, tick);
    assert!(ops.iter().any(|op| op.stock == 1 && op.side == Side::Buy && op.qty == 100));
    assert!(!ops.iter().any(|op| op.stock == 0));
}

#[test]
fn hot_live_quotes_survive_until_close_and_rollback() {
    let (mut state, _) = intraday_fixture(1000);
    Arc::get_mut(state.root_projection.as_mut().unwrap()).unwrap().chain_params[0] = None;
    state.decision = Some((vec![NpcProfile {
        strategy: crate::strategy::StrategyData::hot(3, 0.03, 2000),
        seed: 41,
        next_due: 0,
        attention_base: 1.0,
        retail_style: None,
    }], 0));
    state.seed_own_quote(0, 0, 7, Side::Sell, 1000);
    assert_eq!(state.crossing(0, 0, Side::Buy, 1000).next(), Some(7));
    state.note_quote(0, 0, 8, Side::Buy, 999);
    assert_eq!(state.crossing(0, 0, Side::Sell, 999).next(), Some(8));
    state.release_child_ticket(0, 0, 7).unwrap();
    assert!(state.crossing(0, 0, Side::Buy, 1000).next().is_none());
    state.rollback();
    assert_eq!(state.crossing(0, 0, Side::Buy, 1000).next(), Some(7));
    assert!(state.crossing(0, 0, Side::Sell, 999).next().is_none());
}

#[test]
fn hot_reversal_keeps_external_liquidity_and_only_cancels_conflicts_once() {
    let (mut state, snapshot) = intraday_fixture(1000);
    for (local, stock, serial, side, price) in [
        (0, 0, 7, Side::Sell, 1000),
        (0, 0, 8, Side::Sell, 1002),
        (0, 0, 9, Side::Buy, 999),
        (0, 1, 10, Side::Sell, 999),
        (1, 0, 11, Side::Sell, 999),
    ] {
        state.own_limits.insert((local, stock, serial), (side, price));
    }
    let mut cancels = std::collections::BTreeSet::new();
    for (side, price, expected) in [
        (Side::Buy, 1001, vec![(0, 0, 7)]),
        (Side::Buy, 1000, vec![(0, 0, 7)]),
        (Side::Sell, 998, vec![(0, 0, 7), (0, 0, 9)]),
    ] {
        let op = PendingOp {
            local: 0, stock: 0, side, routed: RoutedPrice::Fixed(price),
            purse_reference: price, qty: 36_700,
        };
        let result = coordination::coordinate_hot(
            &state.own_limits, &snapshot, state.root_projection.as_deref(), op, &mut cancels,
        ).unwrap();
        assert_eq!(result, Some(op), "外部同价和更优价仍可全量成交");
        assert_eq!(cancels.iter().copied().collect::<Vec<_>>(), expected);
    }
    assert_eq!(state.own_limits.len(), 5, "实单终结前不提前释放");
}

#[test]
fn hot_noncontinuous_quote_stays_short_of_own_price_within_daily_limits() {
    let (mut state, _) = intraday_fixture(1000);
    let snapshot = snapshot_arc();
    let mut cancels = std::collections::BTreeSet::new();
    for (side, other, price, old, expected) in [
        (Side::Buy, Side::Sell, 1001, 1000, Some(999)),
        (Side::Sell, Side::Buy, 999, 1000, Some(1001)),
        (Side::Buy, Side::Sell, 900, 900, None),
        (Side::Sell, Side::Buy, 1100, 1100, None),
    ] {
        state.own_limits.insert((0, 0, 1), (other, old));
        let op = PendingOp {
            local: 0, stock: 0, side, routed: RoutedPrice::Fixed(price),
            purse_reference: price, qty: 100,
        };
        let result = coordination::coordinate_hot(
            &state.own_limits, &snapshot, state.root_projection.as_deref(), op, &mut cancels,
        ).unwrap();
        assert_eq!(result, expected.map(|p| PendingOp {
            routed: RoutedPrice::Fixed(p), purse_reference: p, ..op
        }));
    }
    assert!(cancels.is_empty());
}

fn opening_ops(
    state: &mut GroupState,
    indicative: Option<(i64, u64)>,
    blocked: &[StockIdx],
) -> Vec<PendingOp> {
    let mut snapshot = snapshot_arc();
    let input = Arc::make_mut(&mut snapshot);
    input.tick = 2;
    input.calendar =
        super::super::calendar_test_support::open_tick(2, 255, 15, 3, 2, input.civil_date);
    Arc::make_mut(&mut input.stocks)[0].opening_indicative = indicative;
    state.snapshot = Some(Arc::clone(&snapshot));
    state
        .emit_institution_intraday_t0_ops(0, 2, &snapshot, blocked)
        .unwrap()
}

#[test]
fn opening_indicative_must_support_personal_price_and_round_lot() {
    let (mut state, _) = intraday_fixture(1000);
    for no_offer in [None, Some((999, 1_000)), Some((1_001, 1_000)), Some((900, 99))] {
        assert!(opening_ops(&mut state, no_offer, &[]).is_empty());
    }
    let buy = opening_ops(&mut state, Some((900, 299)), &[]);
    let sell = opening_ops(&mut state, Some((1100, 4_000)), &[]);
    assert_eq!(buy.len(), 1);
    assert_eq!(sell.len(), 1);
    assert_eq!((buy[0].side, buy[0].qty), (Side::Buy, 200));
    assert_eq!((sell[0].side, sell[0].qty), (Side::Sell, 1_000));
    let (RoutedPrice::Fixed(bid), RoutedPrice::Fixed(ask)) = (buy[0].routed, sell[0].routed) else {
        panic!("集合竞价必须限价申报");
    };
    assert!((900..1000).contains(&bid) && (1001..=1100).contains(&ask));
    assert_eq!(1000 - bid, ask - 1000);
    assert_eq!((buy[0].purse_reference, sell[0].purse_reference), (bid, 0));
}

#[test]
fn opening_indicative_respects_cash_t1_pending_and_plan_ownership() {
    let (mut state, _) = intraday_fixture(1000);
    let cheap = Some((900, 2_000));
    let expensive = Some((1100, 2_000));
    assert!(opening_ops(&mut state, cheap, &[0]).is_empty());
    Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
    assert!(opening_ops(&mut state, cheap, &[]).is_empty());
    assert!(opening_ops(&mut state, expensive, &[]).is_empty());
    let account = Arc::make_mut(&mut state.accounts[0]);
    account.foreign_active[0] = 0;
    account.cash = 0;
    account.frozen_today[0] = 99_950;
    assert!(opening_ops(&mut state, cheap, &[]).is_empty());
    assert!(opening_ops(&mut state, expensive, &[]).is_empty());
    Arc::make_mut(&mut state.accounts[0]).frozen_today[0] = 99_850;
    assert_eq!(opening_ops(&mut state, expensive, &[])[0].qty, 100);
    Arc::make_mut(&mut state.accounts[0]).shares[0] = 0;
    Arc::make_mut(&mut state.accounts[0]).frozen_today[0] = 0;
    assert!(opening_ops(&mut state, cheap, &[]).is_empty());
}

#[test]
fn opening_indicative_minimum_commission_fits_personal_budget() {
    let (state, _) = intraday_fixture(1000);
    let price = Money::from_cents(10);
    let cost = buy_purse_limit(&state.config, price, 100, Money::ZERO).unwrap().cents();
    assert!(cost > 1100, "低价最小佣金必须高于简单比例估算");
    for (available, expected) in [(cost - 1, 0), (cost, 100)] {
        let mut cash = available * 25;
        let qty = opening::buy_qty(&state.config, 10, 100, 100, &mut cash).unwrap();
        assert_eq!(qty, expected);
        assert_eq!(cash, available * 25 - if expected == 0 { 0 } else { cost });
    }
}

#[test]
fn opening_indicative_yields_to_urgent_paused_and_crossing_orders() {
    let (mut state, _) = intraday_fixture(1000);
    let cheap = Some((900, 2_000));
    let expensive = Some((1100, 2_000));
    intraday_plan(&mut state, Side::Buy, 3000, crate::plans::Urgency::Urgent);
    assert!(opening_ops(&mut state, expensive, &[]).is_empty());
    assert_eq!(opening_ops(&mut state, cheap, &[])[0].side, Side::Buy);
    intraday_plan(&mut state, Side::Sell, 3000, crate::plans::Urgency::Urgent);
    assert!(opening_ops(&mut state, cheap, &[]).is_empty());
    assert_eq!(opening_ops(&mut state, expensive, &[])[0].side, Side::Sell);
    intraday_plan(&mut state, Side::Buy, 3000, crate::plans::Urgency::Normal);
    let id = state
        .plan_book
        .active_investor_plan(crate::AccountId(9), &crate::StockId(0))
        .unwrap()
        .plan_id();
    state
        .plan_book
        .apply(
            id,
            crate::plans::PlanEvent::Paused {
                reason: crate::plans::PauseReason::RiskPressure,
                trading_day: 0,
            },
        )
        .unwrap();
    assert!(opening_ops(&mut state, cheap, &[]).is_empty());
    state.plan_book = crate::plans::PlanBook::default();
    state.seed_own_quote(0, 0, 1, Side::Sell, 900);
    assert!(opening_ops(&mut state, cheap, &[]).is_empty());
}

#[test]
fn intraday_dip_buyer_prices_the_ask_before_crossing() {
    let quotes = |ask| {
        let (mut state, mut snapshot) = intraday_fixture(980);
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.best_ask = ask;
        stock.max_buy_price = 1100;
        state.snapshot = Some(Arc::clone(&snapshot));
        (12..76)
            .flat_map(|tick| {
                state
                    .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                    .unwrap()
            })
            .filter(|op| op.stock == 0 && op.side == Side::Buy)
            .map(|op| match op.routed {
                RoutedPrice::Fixed(price) => price,
                _ => panic!("做 T 低吸应申报限价"),
            })
            .collect::<Vec<_>>()
    };
    let tight = quotes(Some(981));
    assert!(tight.contains(&981), "合理卖一应保留主动买入机会");
    let wide = quotes(Some(1050));
    assert_eq!(wide.len(), tight.len(), "有合法排队空间时改挂被动单");
    assert!(wide.iter().all(|&price| price < 1050), "不跨越宽价差");
    let absent = quotes(None);
    assert!(!absent.is_empty());
    assert!(absent.iter().all(|&price| price <= 980));
}
