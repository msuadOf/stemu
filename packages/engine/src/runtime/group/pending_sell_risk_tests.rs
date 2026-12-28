use super::plan_receipt_tests::{chain_harness, chain_harness_roster, chain_harness_stocks};
use super::*;

const ACCOUNT: crate::AccountId = crate::AccountId(9);
const PRICE: i64 = 1_000;

fn belief_with_peak(peak_cents: Option<i64>) -> crate::strategy::BeliefBook {
    let profile = crate::strategy::StrategyProfile::Institution(
        crate::strategy::InstitutionStyle::DeepValue,
    );
    let mut rng = crate::session::SplitMix64::new(42);
    let analysis = crate::strategy::derive_analysis_profile(&profile, ACCOUNT, &mut rng)
        .expect("分析档案");
    let mut book = crate::strategy::BeliefBook::new(ACCOUNT, profile, analysis, &mut rng);
    book.experience_mut().peak_equity = peak_cents.map(crate::money::Money::from_cents);
    book
}

fn market_at(prices: &[(u32, i64)]) -> crate::strategy::MarketView {
    let stocks = prices
        .iter()
        .map(|&(stock, cents)| {
            let last_price = crate::money::Money::from_cents(cents);
            (
                crate::StockId(stock),
                crate::strategy::StockView {
                    best_bid: None,
                    best_ask: None,
                    last_price,
                    max_buy_price: last_price,
                    daily_upper_limit: last_price,
                    daily_lower_limit: crate::money::Money::ZERO,
                    min_sell_price: last_price,
                    recent_prices: Vec::new(),
                    recent_market_minute_prices: Vec::new(),
                    relative_volume: 1.0,
                    order_book_imbalance: 0.0,
                    limit_seal_ratio: 0.0,
                },
            )
        })
        .collect();
    crate::strategy::MarketView {
        stocks,
        tick: 1,
        market_minute: 0,
    }
}

/// `group_urgency_at_view` 内部的生产风险观察组装（同一函数、同组权威
/// 账户与在途票）。
fn observe(
    state: &GroupState,
    belief: &crate::strategy::BeliefBook,
    market: &crate::strategy::MarketView,
) -> crate::observation::AccountRiskObservation {
    account_risk_observation_at_view(
        state.accounts[0].as_ref(),
        market,
        belief.experience(),
        belief
            .experience()
            .peak_equity
            .expect("口径测试需要个人峰值"),
    )
}

/// 生产调用点级复评（`run_chain_decision` / 宿主复审的同一函数）。
fn risk_at_view(
    state: &GroupState,
    belief: &crate::strategy::BeliefBook,
    market: &crate::strategy::MarketView,
) -> crate::plans::urgency::risk::RiskUrgencyAssessment {
    let accounts: Vec<&GroupAccount> =
        state.accounts.iter().map(std::sync::Arc::as_ref).collect();
    let plan_id = state
        .plan_book
        .active_plan_ids_for_account(ACCOUNT)
        .into_iter()
        .next()
        .expect("红证前置：计划在簿");
    let plan = state.plan_book.plan(plan_id).expect("计划可读").clone();
    let moment = crate::experience::ExperienceMoment {
        civil_date: crate::CivilDate::from_iso("2026-01-05").expect("日期合法"),
        market_minute: 0,
        trading_day: 0,
    };
    let (_, risk) = group_urgency_at_view(
        &accounts,
        belief,
        state.root_projection.as_ref().expect("根部投影在"),
        0,
        market,
        &moment,
        0,
        &plan,
        None,
        None,
    );
    risk
}

fn assessed(
    risk: &crate::plans::urgency::risk::RiskUrgencyAssessment,
) -> (bool, Option<u32>, crate::plans::Urgency) {
    match risk {
        crate::plans::urgency::risk::RiskUrgencyAssessment::Assessed {
            risk_reduction_active,
            account_drawdown_bp,
            urgency,
            ..
        } => (*risk_reduction_active, *account_drawdown_bp, *urgency),
        crate::plans::urgency::risk::RiskUrgencyAssessment::Unavailable { reason } => {
            panic!("风险观察须可评估：{reason}")
        }
    }
}

/// 观察值不含 qty 字段：由市值 / 最新价反推。
fn qty(
    observed: &crate::observation::AccountRiskObservation,
    stock: u32,
    price_cents: i64,
) -> u64 {
    let value = observed
        .positions
        .get(&crate::StockId(stock))
        .unwrap_or_else(|| panic!("风险观察缺股 {stock}"));
    u64::try_from(value.market_value.cents() / price_cents).expect("qty 必为正")
}

/// 生产状态同时维护在途票余量与账户级 `pending_sell_qty` 镜像。
fn set_sell_remaining(state: &mut GroupState, remaining: u64) {
    state
        .child_in_flight
        .get_mut(&(ACCOUNT, crate::StockId(0)))
        .expect("在途票在")
        .remaining = remaining;
    std::sync::Arc::make_mut(&mut state.accounts[0]).pending_sell_qty[0] = remaining;
}

fn drawdown_close(value: Option<f64>, expected: f64) {
    let value = value.expect("回撤须可计算");
    assert!(
        (value - expected).abs() < 1e-12,
        "回撤应为 {expected}，实际 {value}"
    );
}

/// 卖单三态（全未成交、部分成交、在手+在途并存）共用同一权益/权重/
/// drawdown/urgency 口径：
/// - 全未成交：现金 100_000 + 200×1000 = 300_000 = 峰值 ⇒ 0bp/Normal；
///   旧口径只算现金 ⇒ 6667bp/Urgent，`reducing` 也因 shares==0 归零。
/// - 部分成交（挂 200 成 140）：现金 140_000 + 60×1000 = 200_000，
///   峰值 400_000 ⇒ 5000bp；旧口径 6500bp，按原挂出量重算则 1500bp。
/// - 并存：在手 60 + 在途 140 = 200 股、现金 0 ⇒ 同一权益/回撤。
fn assert_sell_case(
    shares: u64,
    remaining: u64,
    cash: i64,
    peak: i64,
    expected: (i64, u64, f64, u32, crate::plans::Urgency),
) {
    let (equity, held, dd, bp, urgency) = expected;
    let mut state = chain_harness(Side::Sell);
    {
        let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
        acct.cash = cash;
        acct.shares[0] = shares;
    }
    set_sell_remaining(&mut state, remaining);
    let belief = belief_with_peak(Some(peak));
    let market = market_at(&[(0, PRICE)]);

    let observed = observe(&state, &belief, &market);
    assert_eq!(observed.equity, crate::money::Money::from_cents(equity));
    assert_eq!(qty(&observed, 0, PRICE), held, "在手 + 在途余量");
    let weight = observed.positions[&crate::StockId(0)]
        .equity_weight
        .unwrap();
    let expected_weight = (held as f64 * PRICE as f64) / equity as f64;
    assert!(
        (weight - expected_weight).abs() < 1e-12,
        "仓位权重应为 {expected_weight}，实际 {weight}"
    );
    drawdown_close(observed.drawdown_from_peak, dd);

    let (active, actual_bp, actual_urgency) = assessed(&risk_at_view(&state, &belief, &market));
    assert_eq!(actual_bp, Some(bp));
    assert_eq!(actual_urgency, urgency);
    assert!(active, "在途卖余量仍是可减仓位");
}

#[test]
fn sell_pending_states_share_one_equity_and_drawdown_basis() {
    // 全未成交：现金 100_000 + 200×1000 = 峰值 300_000 ⇒ 0bp/Normal；
    // 旧口径只算现金 ⇒ 6667bp/Urgent 且 reducing 归零。
    assert_sell_case(
        0,
        200,
        100_000,
        300_000,
        (300_000, 200, 0.0, 0, crate::plans::Urgency::Normal),
    );
    // 部分成交（挂 200 成 140）：140_000 + 60×1000 = 200_000，峰值
    // 400_000 ⇒ 5000bp；旧口径 6500bp，按原挂出量重算则 1500bp。
    assert_sell_case(
        0,
        60,
        140_000,
        400_000,
        (200_000, 60, -0.5, 5_000, crate::plans::Urgency::Urgent),
    );
    // 在手 60 + 在途 140 = 200 股、现金 0 ⇒ 同一权益/回撤。
    assert_sell_case(
        60,
        140,
        0,
        400_000,
        (200_000, 200, -0.5, 5_000, crate::plans::Urgency::Urgent),
    );
}

/// 复审目标差额与当前权益必须分别证明含在途：本用例若同时漏算
/// pending（shares=700/权益1_700_000），Buy 差额仍会碰巧得到1_000，
/// 因而须直接断言当前权益与风险观察持仓各为2_000_000/1_000。
#[test]
fn review_equity_and_held_basis_independently_include_pending_sell() {
    let mut state = chain_harness(Side::Sell);
    {
        let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
        acct.cash = 1_000_000;
        acct.shares[0] = 700;
        acct.pending_sell_qty[0] = 300;
    }
    let market = market_at(&[(0, PRICE)]);
    assert_eq!(
        equity_cents_with_pending(&state.accounts[0], &market),
        crate::money::Money::from_cents(2_000_000),
        "当前权益须含在途300股；漏算只剩1_700_000"
    );
    assert_eq!(
        account_held_qty(&state.accounts[0], 0),
        1_000,
        "经济持仓须为在手700+在途300；漏算只剩700"
    );
    let belief = belief_with_peak(Some(2_000_000));
    let observed = observe(&state, &belief, &market);
    assert_eq!(
        observed.equity,
        crate::money::Money::from_cents(2_000_000),
        "当前风险观察权益须含在途300股"
    );
    assert_eq!(qty(&observed, 0, PRICE), 1_000, "风险观察持仓含在途");
}

/// 多股：股 0 在途 200×1000、股 1 在手 100×2000、现金 100_000。
/// 权益=500_000，两股权重各 0.4。旧口径股 0 缺失 ⇒ 权益 300_000、
/// 股 1 权重 2/3、回撤 4000bp。
#[test]
fn multi_stock_weights_include_in_flight_sell_positions() {
    let mut state = chain_harness_stocks(Side::Sell, 200, 2);
    {
        let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
        acct.cash = 100_000;
        acct.shares[1] = 100;
        acct.pending_sell_qty[0] = 200;
    }
    let belief = belief_with_peak(Some(500_000));
    let market = market_at(&[(0, PRICE), (1, 2_000)]);

    let observed = observe(&state, &belief, &market);
    assert_eq!(observed.equity, crate::money::Money::from_cents(500_000));
    assert_eq!(qty(&observed, 0, PRICE), 200);
    assert_eq!(qty(&observed, 1, 2_000), 100);
    for stock in [0u32, 1] {
        let weight = observed.positions[&crate::StockId(stock)]
            .equity_weight
            .unwrap();
        assert!(
            (weight - 0.4).abs() < 1e-12,
            "股 {stock} 权重应为 0.4：{weight}"
        );
    }
    drawdown_close(observed.drawdown_from_peak, 0.0);
    assert_eq!(assessed(&risk_at_view(&state, &belief, &market)).1, Some(0));
}

/// 非持仓面边界：买单 purse 是现金占用（权益=现金+占用），全成
/// （remaining=0）不造零量持仓。
#[test]
fn buy_purse_is_cash_and_zero_remaining_is_no_position() {
    let mut buy = chain_harness(Side::Buy);
    {
        let acct = std::sync::Arc::make_mut(&mut buy.accounts[0]);
        acct.cash = 100_000;
        acct.buy_purse_held_cents = 200_000;
    }
    let belief = belief_with_peak(Some(300_000));
    let market = market_at(&[(0, PRICE)]);
    let observed = observe(&buy, &belief, &market);
    assert_eq!(observed.equity, crate::money::Money::from_cents(300_000));
    assert!(observed.positions.is_empty(), "买单 purse 不得变成持仓");

    let mut sold = chain_harness(Side::Sell);
    std::sync::Arc::make_mut(&mut sold.accounts[0]).cash = 100_000;
    set_sell_remaining(&mut sold, 0);
    let belief = belief_with_peak(Some(100_000));
    let observed = observe(&sold, &belief, &market);
    assert_eq!(observed.equity, crate::money::Money::from_cents(100_000));
    assert!(observed.positions.is_empty(), "remaining=0 不得造零量条目");
    let (active, drawdown_bp, _) = assessed(&risk_at_view(&sold, &belief, &market));
    assert_eq!(drawdown_bp, Some(0));
    assert!(!active, "已全成的卖单不再提供可减仓位");
}

/// 账户级镜像不受他账户 `ChildTicket` 影响（无票/外票均不漏、不混）。
#[test]
fn account_mirror_ignores_foreign_child_tickets() {
    let mut state =
        chain_harness_roster(Side::Sell, 200, 1, vec![crate::AccountId(8), ACCOUNT]);
    std::sync::Arc::make_mut(&mut state.accounts[0]).cash = 100_000;
    state.child_in_flight.insert(
        (crate::AccountId(8), crate::StockId(0)),
        ChildTicket {
            qty: 500,
            side: Side::Sell,
            price: PRICE,
            order_id: Some(order_id_of(&(0, 7))),
            remaining: 500,
            charged_cents: 0,
            repurchase: None,
        },
    );
    let belief = belief_with_peak(Some(300_000));
    let market = market_at(&[(0, PRICE)]);

    set_sell_remaining(&mut state, 200);
    let own = observe(&state, &belief, &market);
    assert_eq!(qty(&own, 0, PRICE), 200);
    assert_eq!(own.equity, crate::money::Money::from_cents(300_000));
    // 持仓 qty 改读账户级 `pending_sell_qty` 后，风险观察不再经过
    // 名册切片；他账户票 500 股不得混入本账户。
    assert_eq!(qty(&own, 0, PRICE), 200, "他账户在途 500 不得混入");
}

/// 无 `ChildTicket` 的卖单（外部/注入路径）：账户级
/// `pending_sell_qty` 仍须计入持仓与权益。全未成交与部分成交都覆盖。
#[test]
fn mirror_covers_sells_without_child_ticket() {
    for (pending, cash, equity, held) in
        [(200, 100_000, 300_000, 200), (60, 140_000, 200_000, 60)]
    {
        let mut state = chain_harness(Side::Sell);
        state.child_in_flight.clear();
        {
            let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
            acct.cash = cash;
            acct.shares[0] = 0;
            acct.pending_sell_qty[0] = pending;
        }
        let belief = belief_with_peak(Some(equity));
        let market = market_at(&[(0, PRICE)]);
        let observed = observe(&state, &belief, &market);
        assert_eq!(observed.equity, crate::money::Money::from_cents(equity));
        assert_eq!(qty(&observed, 0, PRICE), held, "无票卖单按镜像计入");
        let (active, _, _) = assessed(&risk_at_view(&state, &belief, &market));
        assert!(active, "无票卖单仍提供减仓紧迫度");
        assert_eq!(
            account_held_qty(&state.accounts[0], 0),
            pending,
            "复审资源 held_qty 同源"
        );
    }
}

/// 含在途持仓的成本价与浮动收益：净成本为正时按含在途 qty 摊薄，
/// 回收超过投入时显式不可用（ADR-0011 非正净成本合法）。
#[test]
fn pending_cost_basis_matches_full_position() {
    let mut state = chain_harness(Side::Sell);
    set_sell_remaining(&mut state, 140);
    {
        let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
        acct.cash = 0;
        acct.shares[0] = 60;
        acct.invested_cents[0] = 300_000;
        acct.recovered_cents[0] = 100_000;
    }
    let belief = belief_with_peak(Some(400_000));
    let market = market_at(&[(0, PRICE)]);
    let observed = observe(&state, &belief, &market);
    let position = &observed.positions[&crate::StockId(0)];
    assert_eq!(
        position.unrealized_return,
        Some(0.0),
        "净成本 200_000/200=1000=现价"
    );

    let mut loss = chain_harness(Side::Sell);
    set_sell_remaining(&mut loss, 140);
    {
        let acct = std::sync::Arc::make_mut(&mut loss.accounts[0]);
        acct.cash = 0;
        acct.shares[0] = 60;
        acct.invested_cents[0] = 50_000;
        acct.recovered_cents[0] = 100_000;
    }
    let observed = observe(&loss, &belief, &market);
    assert_eq!(
        observed.positions[&crate::StockId(0)].unrealized_return,
        None,
        "回收超过投入 ⇒ 净成本非正，收益率不可用"
    );
}

/// 外部（无 ChildTicket）在途卖单必须进入持仓投影（`build_root_read_context`
/// 消费的同一函数）。本人观察链另由 external_pending_sell_reaches_root_personal_observation 覆盖。
#[test]
fn external_pending_without_ticket_survives_projected_positions() {
    let mut state = chain_harness(Side::Sell);
    state.child_in_flight.clear();
    {
        let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
        acct.shares[0] = 60;
        acct.pending_sell_qty[0] = 140;
        acct.ever_held[0] = true;
    }
    let positions = projected_positions(&state.accounts[0]);
    assert_eq!(
        positions[&crate::StockId(0)].qty(),
        200,
        "在手 60 + 外部在途 140"
    );
    assert_eq!(positions[&crate::StockId(0)].sellable(), 200);

    {
        let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
        acct.shares[0] = 0;
        acct.pending_sell_qty[0] = 200;
        acct.invested_cents[0] = 300_000;
    }
    let positions = projected_positions(&state.accounts[0]);
    assert_eq!(
        positions[&crate::StockId(0)].qty(),
        200,
        "纯外部在途不得漏记"
    );
    assert_eq!(
        positions[&crate::StockId(0)].cost_price(),
        Some(crate::money::Money::from_cents(1_500)),
        "成本分母=总持仓（300_000/200），不是 shares=0"
    );
}

/// 无个人峰值：显式 Unavailable，不 panic、不伪造回撤。
#[test]
fn missing_personal_peak_keeps_risk_unavailable() {
    let state = chain_harness(Side::Sell);
    let belief = belief_with_peak(None);
    let market = market_at(&[(0, PRICE)]);
    match risk_at_view(&state, &belief, &market) {
        crate::plans::urgency::risk::RiskUrgencyAssessment::Unavailable { reason } => {
            assert!(reason.contains("no own-observed institution equity peak"));
        }
        other => panic!("无峰值须显式 Unavailable：{other:?}"),
    }
}

/// 缺行情：在途持仓估值不得回退到 1 分默认价，必须显式失败。
#[test]
#[should_panic(expected = "组内权益计算缺股")]
fn missing_market_view_fails_explicitly() {
    let mut state = chain_harness(Side::Sell);
    set_sell_remaining(&mut state, 200);
    let belief = belief_with_peak(Some(300_000));
    observe(&state, &belief, &market_at(&[]));
}

/// 估值溢出：价格×数量超出 i64 分域必须显式失败（不得饱和/回退）。
#[test]
#[should_panic(expected = "组内权益持仓估值失败")]
fn valuation_overflow_fails_explicitly() {
    let mut state = chain_harness(Side::Sell);
    set_sell_remaining(&mut state, 200);
    let belief = belief_with_peak(Some(300_000));
    observe(&state, &belief, &market_at(&[(0, i64::MAX / 2)]));
}
