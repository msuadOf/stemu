use super::*;

/// 最小组态：单账户单股，手工置入计划+执行腿+已受理在途票
/// （身份=order_id_of((0, 5))——serial 5 为本票，他单用其他 serial）。
pub(super) fn chain_harness(side: Side) -> GroupState {
    chain_harness_target(side, 200)
}

/// 同 chain_harness，但计划目标/执行腿/子单量可变（terminal fixture
/// 用小目标 100——全额成交即 Completed，不依赖巨量成交）。
fn chain_harness_target(side: Side, target: u64) -> GroupState {
    chain_harness_stocks(side, target, 1)
}

/// 多股变体（风险观察多股/权重断言）：只把股票数与目录扩到
/// `n_stocks`，计划与在途票仍在 StockId(0)。
pub(super) fn chain_harness_stocks(side: Side, target: u64, n_stocks: usize) -> GroupState {
    chain_harness_roster(side, target, n_stocks, vec![crate::AccountId(9)])
}

/// 名册可替换变体（非零 roster_offset / 多账户隔离断言）。
pub(super) fn chain_harness_roster(
    side: Side,
    target: u64,
    n_stocks: usize,
    account_ids: Vec<crate::AccountId>,
) -> GroupState {
    assert!(n_stocks >= 1, "至少一股");
    let mut state = GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![GroupAccount::new(10_000_000, n_stocks)],
        chunk: 8,
        lot: 100,
        config: std::sync::Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_t, _r| TickPlan::default()),
    });
    state.root_projection = Some(std::sync::Arc::new(crate::runtime::world::RootProjection {
        catalog: crate::stock::StockCatalog::from_metas(
            (0..n_stocks)
                .map(|id| crate::stock::StockMeta::new(format!("{:06}", 600_000 + id)))
                .collect(),
        )
        .expect("目录构造"),
        initial_company_facts: Arc::new(
            crate::company::CompanyReadFacts::new(
                (0..n_stocks)
                    .map(|id| {
                        (
                            crate::StockId(id as u32),
                            crate::company::CompanyId(id as u32),
                        )
                    })
                    .collect(),
                (0..n_stocks)
                    .map(|id| {
                        (
                            crate::company::CompanyId(id as u32),
                            (crate::company::CompanyKind::Industrial, 1_000_000),
                        )
                    })
                    .collect(),
            )
            .expect("fixture 发行人事实合法"),
        ),
        chain_params: account_ids.iter().map(|_| None).collect(),
        account_ids,
        auction_ticks: 0,
        closing_auction_ticks: 3,
        session_seed: 1,
        urgency_policy: crate::plans::UrgencyPolicy::default(),
        max_order_qty_limit: Default::default(),
        tick_size_cents: Default::default(),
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
    let civil_date = crate::CivilDate::from_iso("2026-01-05").unwrap();
    state.snapshot = Some(Arc::new(TickSnapshot {
        repurchase_eligibility: Default::default(),
        calendar: crate::runtime::calendar_test_support::open_tick(
            state.cur_tick,
            state.ticks_per_day,
            state.auction_ticks,
            state.closing_auction_ticks,
            1,
            civil_date,
        ),
        tick: state.cur_tick,
        market_minute: 0,
        civil_date,
        stocks: Arc::new(Vec::new()),
    }));
    let account = crate::AccountId(9);
    let code = crate::StockId(0);
    let order_id = order_id_of(&(0, 5));
    let pid = state
        .plan_book
        .create(crate::plans::PlanOpen {
            account,
            code,
            direction: side,
            target: crate::plans::PlanTarget::ShareCount(target),
            opinion: crate::plans::PlanOpinion {
                signal_score_bp: 3_000,
                source: crate::plans::OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: crate::plans::Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .expect("计划创建");
    state
        .plan_book
        .install_execution(pid, target, crate::money::Money::from_cents(1_000), 240)
        .expect("执行腿登记");
    state
        .plan_book
        .record_child_submitted(account, &code, side, order_id, target, 0)
        .expect("子单身份登记");
    state.child_in_flight.insert(
        (account, code),
        ChildTicket {
            qty: target,
            side,
            price: 1_000,
            order_id: Some(order_id),
            remaining: target,
            charged_cents: 0,
            repurchase: None,
        },
    );
    state
}

/// 首日 SSE 休市、次日首开市：重构撤子单与修订必须共用本股 ordinal 0。
#[test]
fn restructure_releases_child_on_stock_day_after_first_reopen() {
    use crate::calendar::{
        CalendarExchange, CalendarPolicy, CivilDate, OfficialCoverageEntry, TradingCalendar,
    };
    use crate::session::exchange_calendar_model::{
        SessionTickLayout, SharedClockInput, SharedDayProgress,
    };
    use crate::session::market_calendar_context::MarketCalendarSource;

    let start = CivilDate::from_iso("2030-01-02").unwrap();
    let current = CivilDate::from_iso("2030-01-03").unwrap();
    let mut policy = CalendarPolicy::current_default_policy().unwrap().spec();
    // 合成休市差异仅服务测试，不预测 2030 年交易所公告。
    policy.official_coverage.push(OfficialCoverageEntry::new(
        CalendarExchange::Sse,
        2030,
        vec![(start, start)],
        "synthetic-test".into(),
        "synthetic-test".into(),
    ));
    policy
        .official_coverage
        .sort_by_key(|entry| (entry.exchange, entry.year));
    let calendar =
        TradingCalendar::from_policy(CalendarPolicy::from_parts(policy).unwrap()).unwrap();
    let source = MarketCalendarSource::new(
        calendar,
        start,
        vec![
            (crate::StockId(0), CalendarExchange::Sse),
            (crate::StockId(1), CalendarExchange::Szse),
        ],
    )
    .unwrap();
    let calendar = source
        .day(current)
        .unwrap()
        .tick(
            SessionTickLayout {
                ticks_per_day: 240,
                auction_ticks: 0,
                closing_auction_ticks: 0,
            },
            SharedClockInput {
                tick: 240,
                completed_shared_sessions: 1,
                progress: SharedDayProgress::Trading { completed_ticks: 0 },
            },
        )
        .unwrap();
    assert_eq!(
        calendar
            .before_projection()
            .completed_shared_session_count(),
        1
    );
    assert_eq!(
        calendar
            .before_projection()
            .stock(crate::StockId(0))
            .unwrap()
            .date_session_ordinal(),
        Some(0)
    );

    let mut state = chain_harness(Side::Buy);
    state.snapshot = Some(Arc::new(TickSnapshot {
        repurchase_eligibility: Default::default(),
        tick: 241,
        market_minute: 240,
        civil_date: current,
        stocks: Arc::new(Vec::new()),
        calendar,
    }));
    let account = crate::AccountId(9);
    let code = crate::StockId(0);
    let plan_id = state
        .plan_book
        .active_investor_plan(account, &code)
        .unwrap()
        .plan_id();
    let mut market = crate::strategy::MarketView {
        tick: 240,
        market_minute: 240,
        stocks: std::collections::BTreeMap::new(),
    };
    market.stocks.insert(
        code,
        crate::strategy::StockView {
            best_bid: None,
            best_ask: None,
            last_price: Money::from_cents(1_000),
            max_buy_price: Money::from_cents(1_100),
            daily_upper_limit: Money::from_cents(1_100),
            daily_lower_limit: Money::ZERO,
            min_sell_price: Money::from_cents(900),
            recent_prices: Vec::new(),
            recent_market_minute_prices: Vec::new(),
            relative_volume: 1.0,
            order_book_imbalance: 0.0,
            limit_seal_ratio: 0.0,
        },
    );
    let revision = crate::plans::PlanRevision {
        reason: crate::plans::RevisionReason::ConstraintsChanged,
        trading_day: 0,
        direction: Side::Buy,
        target: crate::plans::PlanTarget::ShareCount(300),
        opinion: state.plan_book.plan(plan_id).unwrap().opinion(),
        confidence_bp: 8_000,
        urgency: crate::plans::Urgency::Normal,
        below_filled_rationale: None,
    };
    let mut cancels = Vec::new();
    state.apply_lifecycle_action(
        crate::session::PlanLifecycleAction::Restructure {
            account,
            plan_id,
            code,
            child_order_id: Some(order_id_of(&(0, 5))),
            terminating: false,
            revision,
        },
        &market,
        0,
        account,
        &crate::information::NpcInformationState::new(account),
        &mut cancels,
    );
    let plan = state.plan_book.plan(plan_id).unwrap();
    assert_eq!(plan.last_event_trading_day(), 0);
    assert_eq!(plan.review().last_review_trading_day, 0);
    assert_eq!(plan.target(), crate::plans::PlanTarget::ShareCount(300));
    assert!(plan.active_child_order_id().is_none());
    assert_eq!(cancels, vec![(0, 0, 5)]);
}

// Sol 三审修复 3：terminal 记录小型确定性 fixture——target=100 的买
// 计划经**全额成交**（filled==target）到 Completed（不依赖巨量成交或
// D3b 复审终止路径）；腿清空、在途票释放（EchoPlans 的组簿内容面）。
#[test]
fn sol4th_full_fill_completes_plan_to_terminal() {
    let mut state = chain_harness_target(Side::Buy, 100);
    let date = crate::CivilDate::from_iso("2026-01-05").unwrap();
    state.snapshot = Some(Arc::new(TickSnapshot {
        repurchase_eligibility: Default::default(),
        tick: 1,
        market_minute: 0,
        civil_date: date,
        stocks: Arc::new(Vec::new()),
        calendar: crate::runtime::calendar_test_support::open_tick(
            1,
            state.ticks_per_day,
            state.auction_ticks,
            state.closing_auction_ticks,
            1,
            date,
        ),
    }));
    std::sync::Arc::make_mut(&mut state.accounts[0]).cash = 1_000_000;
    state
        .apply_batch_immediate(
            batch(
                Vec::new(),
                vec![FillFact {
                    order: (0, 5),
                    owner: (0, 0),
                    side: Side::Buy,
                    price: 900,
                    qty: 100,
                    commission: 500,
                    stamp_tax: 0,
                    transfer_fee: 1,
                }],
            ),
            1,
            0,
        )
        .expect("有效全额成交事实正常应用");
    state.apply_deferred().expect("全额成交正常推进");
    // terminal 记录不再出现在 active 面——按 id 直查（记录保留在簿）。
    let plan = state
        .plan_book
        .plan_ids()
        .find_map(|pid| {
            state
                .plan_book
                .plan(pid)
                .ok()
                .filter(|p| p.account() == crate::AccountId(9))
        })
        .expect("terminal 计划记录仍在簿");
    assert!(
        matches!(plan.status(), crate::plans::PlanStatus::Completed),
        "filled==target ⇒ Completed（实际 {:?}）",
        plan.status()
    );
    assert!(
        plan.execution().is_none(),
        "terminal 后执行腿清空（无悬挂在途）"
    );
    assert!(
        plan.active_child_order_id().is_none(),
        "terminal 后在途子单身份清空"
    );
    assert!(
        !state
            .child_in_flight
            .contains_key(&(crate::AccountId(9), crate::StockId(0))),
        "全成票释放（下一轮可再报价）"
    );
}

fn batch(entities: Vec<Entity>, fills: Vec<FillFact>) -> DeskBatch {
    DeskBatch {
        repurchase: Vec::new(),
        stock: 0,
        tick: 1,
        round: 0,
        entities,
        fills,
        receipts: Vec::new(),
    }
}

// 3b：票已有身份（serial 5）时，外来单（serial 77）的成交事实必须
// 显式失败——此前以票身份推进外来单的成交量（执行腿被静默吃掉）。
#[test]
fn sol3_fill_with_foreign_order_fails_instead_of_eating_the_leg() {
    let mut state = chain_harness(Side::Buy);
    state
        .apply_batch_immediate(
            batch(
                Vec::new(),
                vec![FillFact {
                    order: (0, 77),
                    owner: (0, 0),
                    side: Side::Buy,
                    price: 1_000,
                    qty: 50,
                    commission: 0,
                    stamp_tax: 0,
                    transfer_fee: 0,
                }],
            ),
            1,
            0,
        )
        .expect("合法外来成交事实正常应用");
    // Sol 六审勘正：外来同键单成交=合法形态（意图路由/测试注入）——
    // 跳过不误挂（Ok 且余量不动），不再显式失败（原 Err 形态实测会
    // 杀死合法外来单的拍——sol7th_foreign 场景红证）。
    state
        .apply_deferred()
        .expect("外来单成交跳过（不构成失败）");
    let plan = state
        .plan_book
        .active_investor_plan(crate::AccountId(9), &crate::StockId(0))
        .expect("计划仍在簿");
    assert_eq!(
        plan.active_child_remaining_qty(),
        Some(200),
        "执行腿余量不被外来单吃掉（跳过——原缺陷形态为静默吃掉 50）"
    );
}

// 2：挂 200 成 100 后——组持仓读面加回**真实未成交余量**（100），
// 不再按原挂出量（200）——与 session 镜像（pending_sell_qty）同口径。
#[test]
fn sol2_held_read_face_tracks_remaining_after_partial_fill() {
    let mut state = chain_harness(Side::Sell);
    // 卖出扣除后（挂单在途）：在手 0；挂出时镜像加 200。
    std::sync::Arc::make_mut(&mut state.accounts[0]).shares[0] = 0;
    std::sync::Arc::make_mut(&mut state.accounts[0]).pending_sell_qty[0] = 200;
    state
        .apply_batch_immediate(
            batch(
                Vec::new(),
                vec![FillFact {
                    order: (0, 5),
                    owner: (0, 0),
                    side: Side::Sell,
                    price: 1_000,
                    qty: 100,
                    commission: 0,
                    stamp_tax: 50,
                    transfer_fee: 1,
                }],
            ),
            1,
            0,
        )
        .expect("有效部分成交事实正常应用");
    state.apply_deferred().expect("本单部分成交正常推进");
    // session 镜像口径（fill 推进减 fill.qty）。
    assert_eq!(state.accounts[0].pending_sell_qty[0], 100, "镜像减成交部分");
    // 组读面必须同口径：在手(0)+在途余量(100)=100——原挂出量口径=200。
    let held = held_qty_with_pending_at(
        &state.accounts[0].shares,
        &state.child_in_flight,
        &[crate::AccountId(9)],
        0,
        0,
    );
    assert_eq!(
        held, 100,
        "组持仓读面=在手+真实未成交余量（与 session 镜像一致）"
    );
    // 票余量与镜像一致（三面统一）。
    let ticket = state
        .child_in_flight
        .get(&(crate::AccountId(9), crate::StockId(0)))
        .expect("部分成交票保留");
    assert_eq!(ticket.remaining, 100, "票实时余量=挂出−成交");
    // Sol 四审修复 1：卖腿不占 purse（charged 仅买腿累计）。
    assert_eq!(ticket.charged_cents, 0, "卖腿无 desk purse 扣减累计");
}

// Sol 四审修复 1 红证：live purse 按 **desk 实际占用** 维护——价优
// 部分成交后 desk 仍持有价优差额（三审反例：限价 1000 挂 200、100 股
// 以 900 成交：purse0=200502、desk 扣减=90000+500+1=90501、desk 余额
// =110001；重算下界=100001，漏计 10000）。预期全部由字面 desk 扣减
// 语义推导（总现金−Σcharge 与 加回值= purse0−Σcharge），不复用实现
// 的费用 helper。
#[test]
fn sol4th_buy_purse_tracks_desk_occupancy_with_price_improvement() {
    let mut state = chain_harness(Side::Buy);
    // 挂出扣款：总现金 1_000_000，purse0=200000 对价+500 最低佣金
    // +2 过户费=200502（desk 余额语义独立推导）。
    const PURSE0: i64 = 200_000 + 500 + 2;
    const CHARGE: i64 = 90_000 + 500 + 1;
    std::sync::Arc::make_mut(&mut state.accounts[0]).cash = 1_000_000 - PURSE0;
    std::sync::Arc::make_mut(&mut state.accounts[0]).buy_purse_held_cents = PURSE0;
    state
        .apply_batch_immediate(
            batch(
                Vec::new(),
                vec![FillFact {
                    order: (0, 5),
                    owner: (0, 0),
                    side: Side::Buy,
                    price: 900,
                    qty: 100,
                    commission: 500,
                    stamp_tax: 0,
                    transfer_fee: 1,
                }],
            ),
            1,
            0,
        )
        .expect("有效部分成交事实正常应用");
    state.apply_deferred().expect("本单部分成交正常推进");
    let face = cash_with_pending_at(&state.accounts[0]);
    assert_eq!(
        face,
        1_000_000 - CHARGE,
        "总现金读面=总现金−desk 实际扣减（价优差额仍在 desk）"
    );
    assert_eq!(
        face - state.accounts[0].cash,
        PURSE0 - CHARGE,
        "在途 purse 加回=desk 余额 110001（价优差额不漏计——重算下界=100001 显红）"
    );
    state
        .apply_batch_immediate(
            batch(
                vec![Entity::CashRefund {
                    local: 0,
                    amount: 10_000,
                }],
                Vec::new(),
            ),
            1,
            0,
        )
        .expect("实际价优退款落账");
    state.apply_deferred().expect("退款批次收尾");
    assert_eq!(cash_with_pending_at(&state.accounts[0]), 1_000_000 - CHARGE);
    assert_eq!(state.accounts[0].buy_purse_held_cents, 100_001);
    assert_eq!(state.accounts[0].cash, 1_000_000 - PURSE0 + 10_000);
    // Abort 验证：票占用随 undo 冲回——读面恢复挂出全额。
    state.rollback();
    let face_after = cash_with_pending_at(&state.accounts[0]);
    assert_eq!(
        face_after - state.accounts[0].cash,
        PURSE0,
        "Abort 冲回 charged——在途 purse 恢复挂出全额"
    );
}

#[test]
fn active_order_count_survives_u16_boundary_and_rollback() {
    let mut state = chain_harness(Side::Sell);
    let count = &mut std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0];
    *count = u16::MAX.into();
    *count += 1;
    state
        .apply_batch_immediate(
            batch(
                vec![Entity::Closed {
                    local: 0,
                    order_serial: 88,
                }],
                Vec::new(),
            ),
            1,
            0,
        )
        .unwrap();
    assert_eq!(u64::from(state.accounts[0].foreign_active[0]), 65_535);
    state.rollback();
    assert_eq!(u64::from(state.accounts[0].foreign_active[0]), 65_536);
}

// 3c：Closed 按订单身份关联释放——他单（serial 88）的终结不释放本票
// （serial 5）；本单的 Closed 正常释放（票+执行腿）。
#[test]
fn sol3_closed_with_foreign_order_keeps_the_ticket() {
    let mut state = chain_harness(Side::Sell);
    std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
    state
        .apply_batch_immediate(
            batch(
                vec![Entity::Closed {
                    local: 0,
                    order_serial: 88,
                }],
                Vec::new(),
            ),
            1,
            0,
        )
        .expect("他单终结批次即时相落账");
    state
        .apply_deferred()
        .expect("他单终结不构成失败（资源实体照常落账）");
    let key = (crate::AccountId(9), crate::StockId(0));
    assert!(
        state.child_in_flight.contains_key(&key),
        "他单的 Closed 不得释放本票（订单身份关联）"
    );
    let plan = state
        .plan_book
        .active_investor_plan(crate::AccountId(9), &crate::StockId(0))
        .expect("计划仍在簿");
    assert!(
        plan.active_child_order_id().is_some(),
        "他单的 Closed 不得释放执行腿"
    );
    // 对照：本单（serial 5）的 Closed 正常释放。
    std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
    state
        .apply_batch_immediate(
            batch(
                vec![Entity::Closed {
                    local: 0,
                    order_serial: 5,
                }],
                Vec::new(),
            ),
            1,
            0,
        )
        .expect("本单终结批次即时相落账");
    state.apply_deferred().expect("本单终结正常释放");
    assert!(
        !state.child_in_flight.contains_key(&key),
        "本单的 Closed 释放在途票"
    );
}
// Sol 三审修复 4：未受理票（order_id=None）的终结关联边界——同
// (账户,股) 唯一挂出守卫下，未受理票的 Closed/拒收回执即本票的终结
//（desk 对被拒单的 Closed 与回执共用同一 serial；票尚无受理身份可比
// 对，(账户,股) 释放是唯一可判定关联）。固化现状语义：释放+卖量镜像
// 回收；若实测发现错误语义即修（本测试为守卫锚）。
#[test]
fn sol4th_unaccepted_ticket_releases_on_closed_and_rejection() {
    // Closed 路径（未受理票）。
    let mut state = chain_harness(Side::Sell);
    let key = (crate::AccountId(9), crate::StockId(0));
    state.child_in_flight.get_mut(&key).expect("票在").order_id = None;
    std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
    std::sync::Arc::make_mut(&mut state.accounts[0]).pending_sell_qty[0] = 200;
    // desk 真实形态：卖单终结 Closed 与余股回流 RefundedShares 成对
    //（镜像回收由 RefundedShares 实体驱动——Sol 五审统一口径）。
    state
        .apply_batch_immediate(
            batch(
                vec![
                    Entity::RefundedShares { local: 0, qty: 200 },
                    Entity::Closed {
                        local: 0,
                        order_serial: 42,
                    },
                ],
                Vec::new(),
            ),
            1,
            0,
        )
        .expect("即时相落账");
    state.apply_deferred().expect("未受理票的 Closed 正常释放");
    assert!(
        !state.child_in_flight.contains_key(&key),
        "未受理票的 Closed 释放在途票（唯一挂出守卫下即本票终结）"
    );
    assert_eq!(
        state.accounts[0].pending_sell_qty[0], 0,
        "卖量镜像随释放回收（余量=挂出全额）"
    );
    // 拒收回执路径（未受理票——被拒单从未受理，serial 无身份可比）。
    let mut state = chain_harness(Side::Sell);
    state.child_in_flight.get_mut(&key).expect("票在").order_id = None;
    std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
    std::sync::Arc::make_mut(&mut state.accounts[0]).pending_sell_qty[0] = 200;
    // desk 拒收形态：RefundedShares（卖单原路退回）+ Closed 与回执
    // 同批（reject() 三件套）。
    state
        .apply_batch_immediate(
            DeskBatch {
                repurchase: Vec::new(),
                stock: 0,
                tick: 1,
                round: 0,
                entities: vec![
                    Entity::RefundedShares { local: 0, qty: 200 },
                    Entity::Closed {
                        local: 0,
                        order_serial: 43,
                    },
                ],
                fills: Vec::new(),
                receipts: vec![crate::runtime::DeskReceipt {
                    order: (0, 43),
                    owner: (0, 0),
                    kind: crate::runtime::ReceiptKind::PriceOutOfBand,
                }],
            },
            1,
            0,
        )
        .expect("未受理票的拒收回执正常应用");
    state.apply_deferred().expect("未受理票的拒收回执正常释放");
    assert!(
        !state.child_in_flight.contains_key(&key),
        "拒收回执释放在途票（被拒单即本票）"
    );
    assert_eq!(
        state.accounts[0].pending_sell_qty[0], 0,
        "卖量镜像随拒收释放回收"
    );
}
