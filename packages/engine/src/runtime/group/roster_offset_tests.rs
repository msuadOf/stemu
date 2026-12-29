use super::*;

#[test]
fn roster_slice_yields_this_groups_segment() {
    let ids = vec![
        crate::AccountId(7),
        crate::AccountId(8),
        crate::AccountId(9),
    ];
    // 组 0（偏移 0）：本组段=前 1 位。
    assert_eq!(
        roster_slice(&ids, 0, 1),
        &[crate::AccountId(7)],
        "组 0 名册段=全局第 0 位"
    );
    // 组 1（偏移 1，组宽 2）：本组段=8/9——裸 local 会取到 7/8。
    assert_eq!(
        roster_slice(&ids, 1, 2),
        &[crate::AccountId(8), crate::AccountId(9)],
        "组 1 名册段须从 offset=1 起（漏偏移即从组 0 起）"
    );
}

/// 尾组补齐空槽：偏移+组宽可超出名册长（per_group=npcs.div_ceil），
/// 须**截断**而非 panic（与修复前 `.get()`→None 的空槽语义一致）。
#[test]
fn roster_slice_truncates_tail_padding_instead_of_panicking() {
    let ids = vec![
        crate::AccountId(7),
        crate::AccountId(8),
        crate::AccountId(9),
    ];
    // 组 1 声明宽 2，但只剩 2 位 ⇒ 恰好；再模拟超出。
    assert_eq!(roster_slice(&ids, 2, 2), &[crate::AccountId(9)]);
    // 偏移等于名册长（全空槽组）：空切片，不 panic。
    assert!(roster_slice(&ids, 3, 2).is_empty());
}

/// 1565 红证：`apply_fill_plan_progress` 用 `fill.owner.1`（**组内**
/// LocalIdx）查全局 `account_ids`，须加 `roster_offset`。
///
/// 漏偏移是**静默**的：尾组 local0 解析成组 0 的账户 ⇒ 该账户无在途票
/// ⇒ `return Ok(())` ⇒ 计划成交推进整段跳过（不 panic、不报错）。
/// 故直接断言**本组计划的 filled_qty 被推进**。
#[test]
fn fill_plan_progress_resolves_owner_within_group_roster() {
    // 全局名册：[0]=组 0 的账户、[1]=本组（组 1）的账户。
    let mine = crate::AccountId(9);
    let other = crate::AccountId(7);
    let code = crate::StockId(0);
    let mut state = GroupState::new(GroupSetup {
        group: 1,
        accounts: vec![GroupAccount::new(10_000_000, 1)],
        chunk: 8,
        lot: 100,
        config: std::sync::Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_t, _r| TickPlan::default()),
    });
    // 本组在全局名册的偏移=1（组 1）。
    state.roster_offset = 1;
    state.root_projection = Some(std::sync::Arc::new(crate::runtime::world::RootProjection {
        catalog: crate::stock::StockCatalog::from_metas(vec![crate::stock::StockMeta::new(
            "600000",
        )])
        .expect("目录构造"),
        initial_company_facts: Arc::new(
            crate::company::CompanyReadFacts::new(
                (0..1)
                    .map(|id| (crate::StockId(id), crate::company::CompanyId(id)))
                    .collect(),
                (0..1)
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
        account_ids: vec![other, mine],
        auction_ticks: 0,
        closing_auction_ticks: 3,
        chain_params: vec![None, None],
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
    // 本组账户的计划 + 执行腿 + 已受理在途票（身份=serial 5）。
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
    let order_id = order_id_of(&(0, 5));
    let pid = state
        .plan_book
        .create(crate::plans::PlanOpen {
            account: mine,
            code,
            direction: Side::Buy,
            target: crate::plans::PlanTarget::ShareCount(200),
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
        .install_execution(pid, 200, crate::money::Money::from_cents(1_000), 240)
        .expect("执行腿登记");
    state
        .plan_book
        .record_child_submitted(mine, &code, Side::Buy, order_id, 200, 0)
        .expect("子单身份登记");
    state.child_in_flight.insert(
        (mine, code),
        ChildTicket {
            qty: 200,
            side: Side::Buy,
            price: 1_000,
            order_id: Some(order_id),
            remaining: 200,
            charged_cents: 0,
            repurchase: None,
        },
    );
    // 成交事实：owner=(组 1, local 0) ⇒ 应解析到全局第 1 位=mine。
    let fill = FillFact {
        order: (0, 5),
        owner: (1, 0),
        side: Side::Buy,
        price: 1_000,
        qty: 100,
        commission: 0,
        stamp_tax: 0,
        transfer_fee: 0,
    };
    state
        .apply_fill_plan_progress(0, &fill)
        .expect("本组成交推进正常");
    let filled = state
        .plan_book
        .active_investor_plan(mine, &code)
        .expect("本组计划仍在")
        .filled_qty();
    assert_eq!(
        filled, 100,
        "本组（roster_offset=1）local0 的成交须推进**本组账户 9** 的计划：\
         漏 roster_offset 会解析成组 0 的账户 7（无在途票 ⇒ 静默跳过，filled=0）"
    );
}

/// 回归测试：计划已无执行腿（`execution == None`）时，残留的未登记在途票
/// 收到成交或受理回报不得忽略 `record_child_submitted` 返回的 `Ok(false)` 并 panic（`在途腿存在`）。
#[test]
fn detached_child_fill_and_accept_without_execution_leg_do_not_panic() {
    let mine = crate::AccountId(7);
    let code = crate::StockId(0);
    let mut state = GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![GroupAccount::new(10_000_000, 1)],
        chunk: 8,
        lot: 100,
        config: std::sync::Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_t, _r| TickPlan::default()),
    });
    state.roster_offset = 0;
    state.root_projection = Some(std::sync::Arc::new(crate::runtime::world::RootProjection {
        catalog: crate::stock::StockCatalog::from_metas(vec![crate::stock::StockMeta::new(
            "600000",
        )])
        .expect("目录构造"),
        initial_company_facts: Arc::new(
            crate::company::CompanyReadFacts::new(
                (0..1)
                    .map(|id| (crate::StockId(id), crate::company::CompanyId(id)))
                    .collect(),
                (0..1)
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
        account_ids: vec![mine],
        auction_ticks: 0,
        closing_auction_ticks: 3,
        chain_params: vec![None],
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
    let order_id = order_id_of(&(0, 9));

    state
        .plan_book
        .create(crate::plans::PlanOpen {
            account: mine,
            code,
            direction: Side::Buy,
            target: crate::plans::PlanTarget::ShareCount(200),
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
    // 刻意不安装 execution leg（模拟修订/暂停清空了执行腿，但票仍在途）
    state.child_in_flight.insert(
        (mine, code),
        ChildTicket {
            qty: 200,
            side: Side::Buy,
            price: 1_000,
            order_id: None,
            remaining: 200,
            charged_cents: 0,
            repurchase: None,
        },
    );
    let fill = FillFact {
        order: (0, 9),
        owner: (0, 0),
        side: Side::Buy,
        price: 1_000,
        qty: 100,
        commission: 0,
        stamp_tax: 0,
        transfer_fee: 0,
    };
    state
        .apply_fill_plan_progress(0, &fill)
        .expect("无执行腿时的脱钩成交不应 panic");
    assert!(
        state.non_plan_orders.contains(&order_id.0),
        "被拒绝收养的脱钩单应记入 non_plan_orders"
    );
    assert_eq!(
        state.child_in_flight.get(&(mine, code)).unwrap().order_id,
        None,
        "未成功登记至计划的票不得强行写入 order_id"
    );

    let serial_2 = order_id_of(&(0, 10)).0;
    state
        .adopt_child_on_accepted(0, 0, serial_2)
        .expect("无执行腿时的脱钩受理不应 panic");
    assert!(state.non_plan_orders.contains(&serial_2));
}

/// 组 g≥1 的链参数须取**本组**投影值，不得与组 0 相同（钉住
/// 2798/3323：裸 local 会静默取到组 0 的链参数——不 panic）。
/// 用**互异的 order_size** 构造，使"取错组"必然显红。
#[test]
fn roster_chain_params_yields_this_groups_params() {
    fn params(order_size: u32) -> crate::strategy::BeliefChainParams {
        crate::strategy::BeliefChainParams {
            position_step_bp: 1_000,
            margin: 0.05,
            order_size,
            daily_plan_review: false,
        }
    }
    // 全局名册三位：组 0 一位（order_size=100）、组 1 两位（200/300）。
    let chain_params = vec![
        Some((params(100), None)),
        Some((params(200), None)),
        Some((params(300), None)),
    ];
    // 组 0：local 0 → 全局 0（order_size=100）。
    let (p0, _) = roster_chain_params(&chain_params, 0, 0).expect("组 0 local0 有链参数");
    assert_eq!(p0.order_size, 100, "组 0 取本组参数");
    // 组 1（偏移 1）：local 0/1 → 全局 1/2（200/300）——裸 local 会取 100/200。
    let (p1a, _) = roster_chain_params(&chain_params, 1, 0).expect("组 1 local0 有链参数");
    let (p1b, _) = roster_chain_params(&chain_params, 1, 1).expect("组 1 local1 有链参数");
    assert_eq!(
        p1a.order_size, 200,
        "组 1 local0 取本组参数（非组 0 的 100）"
    );
    assert_eq!(
        p1b.order_size, 300,
        "组 1 local1 取本组参数（非全局 1 的 200）"
    );
    assert_ne!(
        p1a.order_size, p0.order_size,
        "组 1 链参数不得与组 0 相同（漏 roster_offset 即相等）"
    );
    // 越界位=None（不 panic）。
    assert!(roster_chain_params(&chain_params, 1, 9).is_none());
}

/// 组数多于名册数（npcs=5 / n_groups=4 ⇒ per_group=2 ⇒ 尾组 offset=6
/// > 5）：该组全是补齐空槽，须得**空段**——不得 panic（合法配置，
/// > world.rs 明确以 None 补齐支持）。独立复核发现此前 `assert!` 会
/// > 把该配置打成组线程崩溃。
#[test]
fn roster_slice_empty_for_group_beyond_roster() {
    let ids = vec![
        crate::AccountId(7),
        crate::AccountId(8),
        crate::AccountId(9),
    ];
    assert!(
        roster_slice(&ids, 4, 2).is_empty(),
        "offset>名册长 ⇒ 空段（非 panic）"
    );
    assert!(
        roster_slice(&ids, 3, 2).is_empty(),
        "offset==名册长 ⇒ 空段（尾组全空槽）"
    );
    assert!(
        roster_slice(&ids, 99, 2).is_empty(),
        "远超名册长的偏移同样为空段"
    );
}

/// 切片**起点**必须是本组偏移（不得从 0 起）——漏 roster_offset 的
/// 失效形态正是起点退化为 0（组 g≥1 读到组 0 的账户）。
#[test]
fn roster_slice_starts_at_group_offset_not_zero() {
    let ids = vec![
        crate::AccountId(7),
        crate::AccountId(8),
        crate::AccountId(9),
        crate::AccountId(10),
    ];
    assert_eq!(
        roster_slice(&ids, 2, 2),
        &[crate::AccountId(9), crate::AccountId(10)],
        "组 2 段须从 offset=2 起（起点退化为 0 即漏偏移）"
    );
    assert_ne!(
        roster_slice(&ids, 2, 2),
        &ids[0..2],
        "组 2 段不得与组 0 段相同"
    );
}

#[test]
fn root_read_context_projects_only_selected_local_account() {
    let ids = vec![
        crate::AccountId(200),
        crate::AccountId(201),
        crate::AccountId(202),
        crate::AccountId(203),
    ];
    let roster_offset = 1;
    let selected_local = 1;
    let selected_id = ids[roster_offset + selected_local];
    let projection = crate::runtime::information_fixture::projection(ids.clone());
    let company_facts = Arc::clone(&projection.initial_company_facts);
    let accounts = [
        GroupAccount::new(10_000, 2),
        GroupAccount::new(20_000, 2),
        GroupAccount::new(30_000, 2),
        GroupAccount::new(40_000, 2),
    ];
    let mut selected = accounts[1].clone();
    selected.cash = 20_000;
    selected.buy_purse_held_cents = 1_250;
    selected.shares[0] = 140;
    selected.pending_sell_qty[0] = 25;
    selected.frozen_today[0] = 40;
    selected.invested_cents[0] = 98_000;
    selected.recovered_cents[0] = 21_000;
    selected.ever_held[1] = true;
    let accounts = vec![
        Arc::new(accounts[0].clone()),
        Arc::new(selected),
        Arc::new(accounts[2].clone()),
        Arc::new(accounts[3].clone()),
    ];
    let mut child_in_flight = std::collections::BTreeMap::new();
    child_in_flight.insert(
        (selected_id, crate::StockId(0)),
        ChildTicket {
            qty: 90,
            side: Side::Sell,
            price: 1_000,
            order_id: Some(order_id_of(&(0, 5))),
            remaining: 25,
            charged_cents: 0,
            repurchase: None,
        },
    );
    let date = crate::CivilDate::from_iso("2026-01-05").unwrap();
    let snapshot = TickSnapshot {
        repurchase_eligibility: Default::default(),
        calendar: crate::runtime::calendar_test_support::open_tick(1, 240, 0, 3, 1, date),
        tick: 1,
        market_minute: 0,
        civil_date: date,
        stocks: Arc::new(Vec::new()),
    };

    let context = build_root_read_context(
        &accounts,
        selected_local,
        selected_id,
        &company_facts,
        &Arc::new(crate::information::PublicLibrary::default()),
        &crate::plans::PlanBook::default(),
        snapshot.tick,
        240,
        &snapshot,
        Arc::new(std::collections::BTreeMap::new()),
    );

    let account = &context.accounts[&selected_id];
    assert_eq!(account.cash().cents(), 21_250, "现金含在途买入 purse");
    let held = account.position(&crate::StockId(0)).expect("本人持仓投影");
    assert_eq!(held.qty(), 165, "持仓只加回卖票实时 remaining");
    assert_eq!(held.t1_locked(), 40, "保留 T+1 冻结股数");
    assert_eq!(held.invested_cents(), 98_000, "保留累计买入成交额");
    assert_eq!(held.recovered_cents(), 21_000, "保留累计卖出成交额");
    let ever_held = account
        .position(&crate::StockId(1))
        .expect("曾持有零仓仍保留");
    assert_eq!(ever_held.qty(), 0, "曾持有的零仓条目仍存在");
    assert_eq!(
        context.held_codes(selected_id),
        [crate::StockId(0)].into_iter().collect(),
        "只有实际持仓参与优先抽样，包含在途卖单，不含清仓观察位"
    );
    assert_eq!(
        context.day,
        u32::try_from(
            snapshot
                .calendar
                .before_projection()
                .completed_shared_session_count()
        )
        .expect("会话数在范围内")
    );
    assert_eq!(
        context.market_minute,
        snapshot
            .calendar
            .before_projection()
            .completed_shared_minute_count()
    );
    let projected_ids: Vec<_> = (&context.accounts).into_iter().map(|(id, _)| *id).collect();
    assert_eq!(
        projected_ids,
        vec![selected_id],
        "root observe 只需要并应只投影本次 local 对应账户"
    );
    assert!(
        !projected_ids.contains(&ids[1]) && !projected_ids.contains(&ids[3]),
        "同组其他账户不进入本次 root observe 读面"
    );
    assert!(
        !projected_ids.contains(&crate::AccountId(205)),
        "尾部无全局名册槽位时不构造账户"
    );
}
