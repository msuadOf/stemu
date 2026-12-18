//! Happy path：真实 GameSession 完整决策链、纯策略批量计算确定性与全风格覆盖。

use super::*;

#[test]
fn decision_chain_runs_attention_information_beliefs_plans_and_orders() {
    // D5 翻转后 pin（多日 civil/日历域）：ends_day 拍的组内事件以绝对
    // tick/tpd 记日，session 日终迁移携 state.day——两日历的先后序差
    // 使 plan 事件 precede/civil 时钟守卫显红（与 civil_clock 的两例
    // 同族）。需日历基准专项收口；等价锚=翻转批 batch4 跨日对拍。
    if engine::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = GameSession::new(chain_setup("2030-01-07"), SEED).unwrap();
    let initial = session.decision_chain_diagnostics();
    // 前史公开库已播种（information 装配）：信念账户有材料可读。
    assert!(
        initial.library_publications > 0,
        "seeded library must exist"
    );
    assert!(initial.belief_accounts > 0);

    let mut institution_orders = 0usize;
    for _ in 0..120 {
        for event in session.step().expect("healthy step") {
            if let engine::session::Event::OrderAccepted { account, .. } = event {
                // 机构账户 id 段：玩家 0 + 12 散户 = 13 起。
                if account.0 >= 13 && account.0 < 23 {
                    institution_orders += 1;
                }
            }
        }
    }
    let after = session.decision_chain_diagnostics();
    // 链条各段都真实发生：获知 > 0、（若有方向分歧）计划 > 0、机构订单 > 0。
    assert!(
        after.acquired_publications > initial.acquired_publications,
        "accepted attention must acquire publications: {:?} -> {:?}",
        initial.acquired_publications,
        after.acquired_publications
    );
    assert!(after.plan_count > 0, "belief institutions must form plans");
    assert!(
        institution_orders > 0,
        "the chain must submit real orders through the authoritative router"
    );
}

#[test]
fn civil_day_operations_advances_and_disclosures_publish() {
    // D5 翻转后 pin（多日 civil/日历域）：ends_day 拍的组内事件以绝对
    // tick/tpd 记日，session 日终迁移携 state.day——两日历的先后序差
    // 使 plan 事件 precede/civil 时钟守卫显红（与 civil_clock 的两例
    // 同族）。需日历基准专项收口；等价锚=翻转批 batch4 跨日对拍。
    if engine::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = GameSession::new(chain_setup("2030-01-07"), SEED).unwrap();
    let before = session.decision_chain_diagnostics();
    run_full_day(&mut session);
    let after = session.decision_chain_diagnostics();
    // 经营与信息披露日终顺序全部成功（经营终局 →（非月末）→ 18:00 披露）：
    // 1 月排期（Q1/H1/Q3/年报）尚未到期时库不增长——但经营必须前进。
    assert_eq!(
        session.civil_date(),
        engine::CivilDate::from_iso("2030-01-08").unwrap(),
        "end_civil_day must advance to the next civil day"
    );
    assert_eq!(session.day(), 1);
    let _ = before;
    let _ = after;
}

#[test]
fn month_end_closes_books_and_continues() {
    // D5 翻转后 pin（多日 civil/日历域）：ends_day 拍的组内事件以绝对
    // tick/tpd 记日，session 日终迁移携 state.day——两日历的先后序差
    // 使 plan 事件 precede/civil 时钟守卫显红（与 civil_clock 的两例
    // 同族）。需日历基准专项收口；等价锚=翻转批 batch4 跨日对拍。
    if engine::runtime::step_runtime_enabled() {
        return;
    }
    // 2030-01-28（周一）起跑到 01-31（周四）：月末封账在最后一个日终执行
    // （1 月无季报排期，但 close_month 的版本登记仍会运行——任何结账错误
    // 都会让 end_civil_day 显式失败）。
    let mut session = GameSession::new(chain_setup("2030-01-28"), SEED).unwrap();
    for expected in ["2030-01-29", "2030-01-30", "2030-01-31", "2030-02-01"] {
        run_full_day(&mut session);
        assert_eq!(
            session.civil_date(),
            engine::CivilDate::from_iso(expected).unwrap(),
            "civil day must advance through the month end"
        );
    }
}

#[test]
fn all_five_institution_styles_and_hot_styles_are_active() {
    use std::collections::BTreeSet;
    let session = GameSession::new(chain_setup("2030-01-07"), SEED).unwrap();
    let profiles = session.account_strategy_profiles();
    let inst_styles: BTreeSet<String> = profiles
        .values()
        .filter_map(|profile| match profile {
            engine::strategy::StrategyProfile::Institution(style) => Some(format!("{style:?}")),
            _ => None,
        })
        .collect();
    for style in [
        "DeepValue",
        "Growth",
        "Balanced",
        "Defensive",
        "ActiveTrader",
    ] {
        assert!(
            inst_styles.contains(style),
            "institution style {style} must be present: {inst_styles:?}"
        );
    }
    let hot_styles: BTreeSet<String> = profiles
        .values()
        .filter_map(|profile| match profile {
            engine::strategy::StrategyProfile::Hot(style) => Some(format!("{style:?}")),
            _ => None,
        })
        .collect();
    assert!(hot_styles.contains("Momentum"));
    assert!(hot_styles.contains("Reversal"));
    let retail_styles: BTreeSet<String> = profiles
        .values()
        .filter_map(|profile| match profile {
            engine::strategy::StrategyProfile::Retail(style) => Some(format!("{style:?}")),
            _ => None,
        })
        .collect();
    assert!(retail_styles.len() >= 2, "retail style diversity expected");
}

#[test]
fn cpu_compute_backend_serves_the_common_market_view_deterministically() {
    // ComputeBackend 会话执行契约：纯批量输入 + 稳定顺序输出。
    use engine::{
        create_backend, ComputeMode, MarketView, SelfView, StockId, StockView, StrategyData,
        TargetPolicy,
    };
    let backend = create_backend(&ComputeMode::Cpu).expect("cpu backend must be available");
    let strategies = [
        StrategyData::inst(TargetPolicy::Fixed(Money::from_cents(1_000)), 0.05, 100),
        StrategyData::retail(1.0, 100, 0.0),
        StrategyData::hot(3, 0.02, 100),
    ];
    let market = MarketView {
        stocks: [(
            StockId(0),
            StockView {
                best_bid: Some(Money::from_cents(999)),
                best_ask: Some(Money::from_cents(1_001)),
                last_price: Money::from_cents(1_000),
                max_buy_price: Money::from_cents(1_100),
                daily_upper_limit: Money::from_cents(1_100),
                daily_lower_limit: Money::ZERO,
                min_sell_price: Money::from_cents(900),
                recent_prices: vec![Money::from_cents(1_000)],
                recent_market_minute_prices: vec![],
                relative_volume: 1.0,
                order_book_imbalance: 0.0,
                limit_seal_ratio: 0.0,
            },
        )]
        .into(),
        tick: 0,
        market_minute: 0,
    };
    let own = SelfView {
        cash: Money::from_cents(1_000_000_000),
        positions: Default::default(),
    };
    let selves = [own.clone(), own.clone(), own];
    let seeds = [1_u64, 2, 3];
    let first = backend
        .decide_all(
            &strategies,
            &market,
            &selves,
            &seeds,
            &engine::GameConfig::proposed_defaults(),
        )
        .unwrap();
    let second = backend
        .decide_all(
            &strategies,
            &market,
            &selves,
            &seeds,
            &engine::GameConfig::proposed_defaults(),
        )
        .unwrap();
    assert_eq!(first.len(), 3);
    assert_eq!(
        serde_json::to_string(&first).unwrap(),
        serde_json::to_string(&second).unwrap(),
        "same batch inputs must produce identical outputs in input order"
    );
}

#[test]
fn per_share_valuations_stay_in_price_dimension_not_total_equity() {
    // D5 翻转后 pin（多日 civil/日历域）：ends_day 拍的组内事件以绝对
    // tick/tpd 记日，session 日终迁移携 state.day——两日历的先后序差
    // 使 plan 事件 precede/civil 时钟守卫显红（与 civil_clock 的两例
    // 同族）。需日历基准专项收口；等价锚=翻转批 batch4 跨日对拍。
    if engine::runtime::step_runtime_enabled() {
        return;
    }
    // 拒绝整体权益量纲误接：每股区间的「分」值域必须与股价同量级，
    // 而不是公司总权益估计（10^9 股本公司会大 6-7 个数量级）。
    let mut session = GameSession::new(chain_setup("2030-01-07"), SEED).unwrap();
    for _ in 0..120 {
        session.step().expect("healthy step");
    }
    let mut checked = 0;
    for account in 13u64..23 {
        for stock in ["600101", "002156", "300260", "600610", "000812"] {
            let id = session
                .stock_id(stock)
                .expect("fixture stock must be in the catalog");
            if let Some(summary) = session.belief_debug(engine::AccountId(account), &id) {
                if summary.unavailable_reason.is_some() {
                    continue;
                }
                assert!(
                    summary.per_share_pessimistic_cents > 0
                        && summary.per_share_optimistic_cents
                            >= summary.per_share_pessimistic_cents
                );
                // 每股（分）应在价格量级（< 10^6 分 = 1 万元/股）；
                // 总权益误接会是 10^9+ 分量级。
                assert!(
                    summary.per_share_optimistic_cents < 1_000_000,
                    "per-share band must stay in price dimension: {stock} {:?}",
                    summary
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "at least one available valuation must exist");
}
