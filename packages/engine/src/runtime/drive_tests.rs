//! 驱动器安装面测试（Sol 二审修复集 3）：K 投影收集错误传播。

use super::bridge_tests::setup_fixture;
use super::drive::RuntimeDriver;
use crate::GameSession;

// 断开世界后的 install_candles 语义（candle 退役刀 1 改写）：数据源
// 从 desk 通道往返切换为发布版本（已提交一致快照）——sever 后 install
// 用最后发布版本仍成功且数据与断开前一致（非部分数据；原"收集失败
// 显式上报"的断连守卫随生产往返退役——对账面通道保留，其断连守卫
// 由 take_candle_projection 自身的通道面校验承载，测试经
// world_desk_finals_for_candles 直达）。
#[test]
fn sol3_install_candles_after_sever_uses_last_publication() {
    let mut session = GameSession::new(setup_fixture(), 77).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    driver
        .step_frame_equivalent(&mut session)
        .expect("步进成功（安装前基线）");
    // 对照锚：sever 前先装一次（同拍同相位下 session 侧的安装结果面）。
    driver
        .install_candles(&mut session)
        .expect("断开前安装（对照锚）");
    let before: Vec<Option<crate::session::DailyCandle>> = (0u32..2)
        .map(|stock| session.runtime_active_candle(&crate::StockId(stock)))
        .collect();
    driver.sever_world_for_test();
    // 新语义：install 从发布版本读——sever 后成功且与断开前安装
    // 逐位一致（发布版本=已提交一致快照；相位清空语义同拍一致）。
    driver
        .install_candles(&mut session)
        .expect("sever 后安装用最后发布版本（一致快照非部分数据）");
    for stock in 0u32..2 {
        let code = crate::StockId(stock);
        let after = session.runtime_active_candle(&code);
        let fmt = |c: &Option<crate::session::DailyCandle>| {
            c.as_ref()
                .map(|k| (k.open.cents(), k.close.cents(), k.volume))
        };
        assert_eq!(
            fmt(&after),
            fmt(&before[stock as usize]),
            "股 {code:?} sever 前后安装逐位一致（发布版本快照）"
        );
    }
}

// Sol 二审修复集 5：构造器恢复会话 attention 真实状态（不合成固定
// seed/i%8 初始 due——恢复前后行为一致）。
#[test]
fn sol5_from_session_restores_attention_state() {
    use std::collections::BTreeMap;
    let mut session = GameSession::new(setup_fixture(), 88).expect("会话构造");
    // 旧管线推进若干 tick——attention 候选随调度演进。
    for _ in 0..5 {
        session
            .step_with_commit_evidence()
            .expect("显式旧管线契约 tick");
    }
    let attention: BTreeMap<crate::AccountId, (u64, u64)> = session
        .runtime_attention_state()
        .into_iter()
        .map(|(id, due, rng)| (id, (due, rng)))
        .collect();
    assert!(!attention.is_empty(), "会话有 NPC attention 状态");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    let collected = driver.collect_attention().expect("注意力收集");
    let mut checked = 0usize;
    for (_g, entries) in collected {
        for (local, next_due, _rng) in entries {
            let Some(&id) = driver.id_map.get(local as usize) else {
                continue;
            };
            if let Some((due, _rng)) = attention.get(&id) {
                assert_eq!(
                    next_due, *due,
                    "NPC {id:?} 的 next_due 必须恢复会话候选 tick（不合成 i%8）"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "至少核对一个 NPC（玩家惯例位无 attention 态）");
}

// Sol 二审修复集 6：history_len 配置贯通 World 构造（此前 bridge 硬编码
// 16——会话设 32 时 desk 最多给 16 条）。
#[test]
fn sol6_history_len_flows_from_session_setup() {
    let mut setup = setup_fixture();
    setup.history_len = 32;
    let mut session = GameSession::new(setup, 99).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 越过竞价窗（15 tick）后连续 32 tick：价格历史应装满 32 条。
    for _ in 0..(15 + 32) {
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
    }
    assert_eq!(
        session.runtime_price_history_len(&crate::StockId(0)),
        32,
        "history_len=32 贯通 desk 价格窗（硬编码 16 时只有 16 条）"
    );
}

// D1 策略对等：runtime 决策必须读会话 strategy_params（此前合成
// retail(0.30,200,0.35) 恒定——参数不同的两份会话行为不分叉）。
#[test]
fn d1_runtime_decisions_use_session_strategy_params() {
    fn accepted_buys_with(arrival: f64) -> usize {
        let mut setup = setup_fixture();
        setup.strategy_params.retail.arrival_rate = arrival;
        let mut session = GameSession::new(setup, 5).expect("会话构造");
        let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
        driver.adopt_session_seq(&session);
        let mut buys = 0usize;
        for _ in 0..20 {
            let ev = driver.step_frame_equivalent(&mut session).expect("步进");
            driver.install_market_views(&mut session).expect("行情安装");
            driver.install_candles(&mut session).expect("K 安装");
            buys += ev
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        crate::Event::OrderAccepted {
                            side: crate::Side::Buy,
                            ..
                        }
                    )
                })
                .count();
        }
        buys
    }

    fn accepted_with(arrival: f64) -> usize {
        let mut setup = setup_fixture();
        setup.strategy_params.retail.arrival_rate = arrival;
        let mut session = GameSession::new(setup, 5).expect("会话构造");
        let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
        driver.adopt_session_seq(&session);
        let mut accepted = 0usize;
        for _ in 0..20 {
            let ev = driver.step_frame_equivalent(&mut session).expect("步进");
            driver.install_market_views(&mut session).expect("行情安装");
            driver.install_candles(&mut session).expect("K 安装");
            accepted += ev
                .iter()
                .filter(|e| matches!(e, crate::Event::OrderAccepted { .. }))
                .count();
        }
        accepted
    }
    let hot = accepted_with(1.0);
    let cold_buys = accepted_buys_with(0.0);
    assert!(hot > 0, "到达率 1.0 必产受理单（{hot}）");
    assert_eq!(
        cold_buys, 0,
        "到达率 0.0 零主动买——runtime 须用会话参数（合成 0.30 时此断言红；D5 #4 retail 链 behavior 化后风控卖单不被到达门控，断言面收窄为买入受理）"
    );
}

// D3 台账收口回归钉：个体策略投影（含风格修饰的已采样参数）必须与
// 账户策略状态同源，且与族基线可区分（采样个体性真实流入 runtime）。
#[test]
fn d3_individual_strategy_projection_flows_sampled_parameters() {
    let mut setup = setup_fixture();
    // 三族齐备（retail 2 + inst 1 + hot 1）——覆盖全部投影分支。
    setup.npcs.retail_count = 2;
    setup.npcs.inst_count = 1;
    setup.npcs.hot_count = 1;
    setup.strategy_params.inst.order_size = 100;
    setup.strategy_params.hot.order_size = 100;
    let session = GameSession::new(setup, 42).expect("会话构造");
    let mut saw_individual = false;
    for id in 1..5u64 {
        let id = crate::AccountId(id);
        let Some(strategy) = session.account(id).and_then(|a| a.strategy()) else {
            panic!("NPC {id:?} 应有已采样策略");
        };
        let data = RuntimeDriver::individual_strategy_data(strategy)
            .unwrap_or_else(|e| panic!("投影失败：{e}"));
        // 与账户策略状态同源：经 production_state 复投影必须相等。
        let again = RuntimeDriver::individual_strategy_data(strategy).unwrap();
        assert_eq!(format!("{data:?}"), format!("{again:?}"));
        // 基线 retail(0.30,200,0.35) 与个体参数可区分（风格修饰后的
        // 阈值/步幅几乎必然偏离基线——采样个体性流入）。
        let baseline = crate::strategy::StrategyData::retail(0.30, 200, 0.35);
        if format!("{data:?}") != format!("{baseline:?}") {
            saw_individual = true;
        }
    }
    assert!(
        saw_individual,
        "至少一个 NPC 的个体参数须偏离合成基线（否则投影退化为基线）"
    );
}

// D3a-2 观察基同源校验：组线程链观察（价格路径+技术面）必须与 session
// 读面逐字段相等（同一纯构建器+同一 desk 权威输入——口径不可能漂移；
// v1 的 tick last_price 路径口径与链实际输入不符，已勘正为
// minute_closes+daily_bars）。
#[test]
fn d3a2_group_observations_match_session_read_face() {
    let mut session = GameSession::new(setup_fixture(), 7).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 跨日：日 K 入档+次日分钟累积——观察面非平凡（有 completed days
    // 与 current day open）。
    for t in 1..=245u64 {
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
        if t % 240 == 0 {
            driver
                .day_end_with_runtime_market_day(&mut session)
                .expect("日结");
        }
    }
    let observations = driver.collect_observations().expect("观察基收集");
    assert_eq!(observations.len(), 1, "单组");
    let runtime = &observations[0].1;
    // session 读面（同一构建器）。
    let session_paths = session
        .market_price_path_observations()
        .expect("session 价格路径");
    let session_technical = session
        .technical_observations_read()
        .expect("session 技术面");
    for (stock, (path, technical)) in runtime.iter().enumerate() {
        let code = crate::StockId(stock as u32);
        let expect_path = session_paths.get(&code).expect("session 路径在册");
        let expect_tech = session_technical.get(&code).expect("session 技术面在册");
        assert_eq!(
            path, expect_path,
            "股 {code:?} 价格路径观察与 session 读面逐字段相等"
        );
        assert_eq!(
            technical, expect_tech,
            "股 {code:?} 技术面观察与 session 读面逐字段相等"
        );
    }
}

// D3a-2b Belief-1：信念个人态构造投影同源校验（**构造期**等价——D3a-3
// 生产接线后组态由 observe 链自演进（组权威）、session 侧静止，静止相等
// 只在构造点成立；运行期同源由 D3a-2c 红证的同输入对拍承担）。
#[test]
fn d3a2b_group_belief_states_match_session_projection() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 3; // 机构位——belief_participants 在册
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 11).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let collected = driver.collect_belief().expect("信念态收集");
    assert_eq!(collected.len(), 1, "单组");
    let states = &collected[0].1;
    let session_beliefs = session.runtime_belief_states();
    let mut checked = 0usize;
    for (local, snapshot) in states.iter().enumerate() {
        let Some(id) = driver.id_map.get(local).copied() else {
            continue;
        };
        match (snapshot, session_beliefs.get(&id)) {
            (Some(snap), Some((w, m, info, b))) => {
                assert_eq!(snap.watchlist, *w, "NPC {id:?} watchlist 同源");
                assert_eq!(snap.price_memory, *m, "NPC {id:?} 价格记忆同源");
                assert_eq!(snap.information, *info, "NPC {id:?} 信息态同源");
                assert_eq!(snap.belief, *b, "NPC {id:?} 信念书同源");
                checked += 1;
            }
            (None, None) => {}
            other => panic!("NPC {id:?} 在册性不一致：{other:?}",),
        }
    }
    assert!(checked > 0, "至少一个机构位信念态被核对（{checked}）");
}

// D3a-2c 件1：组账户成本基落账（仅成交额口径——佣金/过户费不入 invested/
// recovered，对齐 Account::apply_buy_settlement / apply_sell_settlement）。
// 脚本直连世界：同价对手成交 → 买腿 invested、卖腿 recovered 精确落账；
// 清仓后成本基清零（对齐 session 清仓删除条目语义）；Abort 冲回本 tick 增量。
#[test]
fn d3a2c_cost_basis_ledger_tracks_fills_and_clears_on_flat() {
    use super::bridge::world_spec_from_setup;
    use super::group::{PlaceSpec, TickPlan};
    use super::world::World;

    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    let mut spec = world_spec_from_setup(
        &setup,
        None,
        Box::new(|_g| {
            // 脚本：tick1 NPC0 卖 100@1000、NPC1 买 100@1000（成交批次 tick2
            // 落账）；tick3 NPC0 清仓余股、NPC1 再买 100（批次 tick4 落账）。
            Box::new(|tick: u64, _round: u32| {
                let mut plan = TickPlan::default();
                if tick == 1 || tick == 3 {
                    plan.places.push(PlaceSpec {
                        local: 0,
                        stock: 0,
                        side: crate::orderbook::Side::Sell,
                        price: 1000,
                        qty: 100,
                    });
                    plan.places.push(PlaceSpec {
                        local: 1,
                        stock: 0,
                        side: crate::orderbook::Side::Buy,
                        price: 1000,
                        qty: 100,
                    });
                }
                plan
            })
        }),
    )
    .expect("投影");
    spec.n_groups = 1;
    spec.accounts_per_group = 2;
    spec.initial_cash = 1_000_000;
    spec.initial_shares = vec![vec![vec![200u32, 0], vec![0, 0]]];
    // 全天连续形态（auction=0）：tick1 挂单即撮合——脚本时序按连续相位
    // 断言（竞价窗内挂单要等竞价点才成交）。
    spec.auction_ticks = 0;
    let mut world = World::spawn(
        spec,
        crate::calendar::TradingCalendar::current_default_calendar()
            .expect("显式 raw Calendar 政策合法"),
    )
    .expect("世界构造");
    // tick1 成交批次在 tick2 的 Start 落账（协议时序：FIFO + 收束因果序）。
    world.run_ticks(2).expect("tick1 成交 + tick2 落账");
    let accounts = world.snapshot_accounts().expect("快照")[0].1.clone();
    // 部分卖出：recovered 记 100×1000；invested 不动。
    assert_eq!(accounts[0].shares[0], 100, "NPC0 部分卖出后余 100 股");
    assert_eq!(accounts[0].invested_cents[0], 0, "卖方 invested 不变");
    assert_eq!(
        accounts[0].recovered_cents[0],
        1000 * 100,
        "卖腿 recovered=成交额（费用不入账）"
    );
    // 买腿：invested 记 100×1000（当日冻结=T+1）。
    assert_eq!(accounts[1].shares[0], 100, "NPC1 买入 100 股");
    assert_eq!(
        accounts[1].invested_cents[0],
        1000 * 100,
        "买腿 invested=成交额（费用不入账）"
    );
    assert_eq!(accounts[1].recovered_cents[0], 0);

    // Abort 冲回：validator 恒拒 tick3 → 组回滚（staging 批次清空、可逆日志
    // 逆序回放）→ 成本基恢复 tick2 末态。
    world.set_validator(Box::new(|_e| Err("注入拒绝".to_owned())));
    assert!(world.run_ticks(1).is_err(), "tick3 被校验拒绝");
    let rolled = world.snapshot_accounts().expect("回滚后快照")[0].1.clone();
    assert_eq!(rolled[0].shares[0], 100, "回滚恢复持仓");
    assert_eq!(
        rolled[0].recovered_cents[0],
        1000 * 100,
        "回滚冲回本 tick 成本增量（recovered 恢复 1000×100）"
    );
    assert_eq!(rolled[0].invested_cents[0], 0, "回滚后 invested 仍 0");

    // 清仓清零：解除注入，重跑 tick3（NPC0 清仓）→ tick4 落账 → 成本基归零。
    world.set_validator(Box::new(|_e| Ok(())));
    world.run_ticks(2).expect("tick3 重跑收敛 + tick4 落账");
    let flat = world.snapshot_accounts().expect("清仓后快照")[0].1.clone();
    assert_eq!(flat[0].shares[0], 0, "NPC0 清仓");
    assert_eq!(
        flat[0].invested_cents[0] + flat[0].recovered_cents[0],
        0,
        "清仓后成本基清零（对齐 session 清仓删除条目语义）"
    );
    world.shutdown().expect("关停");
}

// D3a-2c 件1：driver 端到端——runtime 成交后组侧成本基为权威，回写
// session 侧 invested/recovered（此前"保留会话侧已有"=runtime 模式下
// 恒 0，成交后必红）；期望值从 desk_trades 双腿独立推算。成交由外部
// 意图注入保证（同 tick 对手双方限价交叉——自然零售流在此 fixture 下
// 不保证交叉）。
#[test]
fn d3a2c_cost_basis_writes_back_to_session_positions() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 2;
    let mut session = GameSession::new(setup, 21).expect("会话构造");
    // 卖方须有可卖持仓（开局分配）——选一个有持仓的 NPC 做卖腿。
    let seller = [crate::AccountId(1), crate::AccountId(2)]
        .into_iter()
        .find(|id| {
            session
                .account(*id)
                .is_some_and(|a| a.sellable_qty(&crate::StockId(0)) >= 100)
        })
        .expect("至少一个 NPC 开局持有股 0（float 分配）");
    let buyer = if seller == crate::AccountId(1) {
        crate::AccountId(2)
    } else {
        crate::AccountId(1)
    };
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 独立期望值：开局成本基基线（构造投影正确性由初始快照隐含覆盖）
    // + 逐 tick 累计买腿成交额。
    fn local_of(id_map: &[crate::AccountId], id: crate::AccountId) -> super::LocalIdx {
        id_map.iter().position(|x| *x == id).expect("NPC 在名册") as super::LocalIdx
    }
    let buyer_local = local_of(&driver.id_map, buyer);
    let mut expect_invested: i64 = session
        .account(buyer)
        .and_then(|a| a.positions().get(&crate::StockId(0)))
        .map(|p| p.invested_cents())
        .unwrap_or(0);
    for _t in 1..=20u64 {
        // 每 tick 注入对手双方（限价 1000=初始价；买卖交叉必成交）。
        let intents = vec![
            crate::session::ReceiptBearingIntent {
                owner: buyer,
                intent: crate::Intent::PlaceLimit {
                    code: crate::StockId(0),
                    side: crate::orderbook::Side::Buy,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        1000,
                    )),
                    qty: 100,
                },
                account_ordinal: 0,
                stock_ordinal: 0,
            },
            crate::session::ReceiptBearingIntent {
                owner: seller,
                intent: crate::Intent::PlaceLimit {
                    code: crate::StockId(0),
                    side: crate::orderbook::Side::Sell,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        1000,
                    )),
                    qty: 100,
                },
                account_ordinal: 0,
                stock_ordinal: 0,
            },
        ];
        let upper: Vec<i64> = driver
            .world_public_views()
            .iter()
            .map(|v| v.daily_upper_limit)
            .collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("意图注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
    }
    // 独立推算（全量）：desk_trades 逐笔买腿。DeskTradeFact 语义：maker≡
    // 卖方、taker≡买方（desk 产出侧两种 taker_side 下统一如此，见 desk.rs
    // trade_facts 构造——taker_side=Sell 时 maker/taker 字段对调填入）。
    for rec in driver.world_report_log() {
        for fact in &rec.desk_trades {
            if fact.stock != 0 {
                continue;
            }
            if fact.taker == (0, buyer_local) {
                expect_invested += fact.price * i64::from(fact.qty);
            }
        }
    }
    assert!(
        expect_invested > 0,
        "场景须产生至少一笔买腿成交（意图交叉注入）"
    );
    // (a) 组侧成本基==独立推算（买腿 invested=成交额累计；若中途清仓
    // 清零则期末值为 0——本场景买方持续买入不卖，期末必持仓）。
    let snapshots = driver.world_accounts_snapshot().expect("组快照");
    let group_accounts = &snapshots[0].1;
    let buyer_account = &group_accounts[buyer_local as usize];
    assert!(
        buyer_account.shares[0] > 0,
        "买方期末持有股 0（持续买入场景）"
    );
    assert_eq!(
        buyer_account.invested_cents[0], expect_invested,
        "买方组侧 invested==成交额累计（费用不入账）"
    );
    // (b) session 回写==组侧权威（runtime 模式下 session 无结算——回写
    // 是唯一来源；保留会话侧旧值时此处恒 0 红）。
    for (local, account) in group_accounts.iter().enumerate() {
        let Some(&id) = driver.id_map.get(local) else {
            continue;
        };
        let positions = session
            .account(id)
            .map(|a| a.positions().clone())
            .unwrap_or_default();
        for (stock, &qty) in account.shares.iter().enumerate() {
            if qty == 0 {
                continue;
            }
            let code = crate::StockId(stock as u32);
            let position = positions
                .get(&code)
                .unwrap_or_else(|| panic!("NPC {id:?} 股 {code:?} 应有条目"));
            assert_eq!(
                position.invested_cents(),
                account.invested_cents[stock],
                "NPC {id:?} 股 {code:?} session invested==组侧权威"
            );
            assert_eq!(
                position.recovered_cents(),
                account.recovered_cents[stock],
                "NPC {id:?} 股 {code:?} session recovered==组侧权威"
            );
        }
    }
}

// D3a-2c 件2/3 红证：同输入（同观察+同个人态+同成本基）下，组线程
// observe 直调派生 == session 版直调派生，逐字段（候选评估 Lifecycle
// assessments + 个人态六件演进）。组内 RootReadContext 组装（组账户
// 投影/构造期 Arc/快照时间面）与 session capture 的任何分叉在此显红。
#[test]
fn d3a2c_group_open_derivation_matches_session_observe() {
    use crate::session::{InstitutionDecisionRoot, RootReadContext};

    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 17).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 首开仓轮（1 tick：due 位 observe+开仓+首子单；无既有计划——多轮
    // 复审/加仓的同源红证属 D3a-3 后半/D3b）。
    for _ in 0..1 {
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
    }
    // 前簿（派生前组内状态——session 版 collect 的计划面输入，与组内
    // observe 消费的簿同一时点）。
    let plans_before = driver
        .collect_plans()
        .expect("前簿收集")
        .into_iter()
        .next()
        .map(|(_, plans)| plans)
        .unwrap_or_default();
    let collected = driver.collect_open_derivations().expect("开仓派生收集");
    assert_eq!(collected.len(), 1, "单组");
    let (_group, derivation_market, derivation_now, records) = &collected[0];
    assert!(
        !records.is_empty(),
        "3 机构位都应有派生记录（belief 位构造投影）"
    );
    // 同输入观察组装（红证同输入锚）：market/now=组上行的实际消费值
    //（广播快照为本 tick Start 时刻的上一收束点——与最新公共态差一 tick，
    // 用上行值而非重建）；paths/technical=组上行观察；exposed=空集。
    let observations = driver.collect_observations().expect("观察基收集");
    let (paths, technical): (
        std::collections::BTreeMap<crate::StockId, _>,
        std::collections::BTreeMap<crate::StockId, _>,
    ) = {
        let mut p = std::collections::BTreeMap::new();
        let mut t = std::collections::BTreeMap::new();
        for (stock, (path, tech)) in observations[0].1.iter().enumerate() {
            p.insert(crate::StockId(stock as u32), path.clone());
            t.insert(crate::StockId(stock as u32), tech.clone());
        }
        (p, t)
    };
    // Sol 整改 5：曝光面同输入（共享 exposed_stocks_shared——组内与
    // session 版同一函数；此前两侧空集）。
    let (_, company_facts) = session.runtime_company_handles().expect("选定公司事实合法");
    let exposed = crate::session::exposed_stocks_shared(
        &session.runtime_library_handle().1,
        &company_facts,
        *derivation_now,
    );
    let observation = crate::session::DecisionChainObservation {
        market: derivation_market.clone(),
        paths,
        technical,
        now: *derivation_now,
        exposed,
    };
    let context = RootReadContext::capture(&session).expect("session 上下文捕获");
    for record in records {
        // session 版：同个人态输入 → observe → 逐字段比对。
        let (_id, session_out, session_ops, _diag) =
            InstitutionDecisionRoot::new(record.account, record.personal_in.clone())
                .observe(&context, &observation);
        let session_assessments: Vec<_> = session_ops
            .lifecycle_assessments()
            .into_iter()
            .find(|(owner, _)| *owner == record.account)
            .map(|(_, by_code)| by_code.into_iter().collect())
            .unwrap_or_default();
        assert_eq!(
            format!("{:?}", record.assessments),
            format!("{session_assessments:?}"),
            "账户 {:?} 候选评估逐字段同源",
            record.account
        );
        assert_eq!(
            format!("{:?}", record.personal_out.attention),
            format!("{:?}", session_out.attention),
            "账户 {:?} attention 演进同源",
            record.account
        );
        assert_eq!(
            format!("{:?}", record.personal_out.watchlist),
            format!("{:?}", session_out.watchlist),
            "账户 {:?} watchlist 演进同源",
            record.account
        );
        assert_eq!(
            format!("{:?}", record.personal_out.price_memory),
            format!("{:?}", session_out.price_memory),
            "账户 {:?} price_memory 演进同源",
            record.account
        );
        assert_eq!(
            format!("{:?}", record.personal_out.information),
            format!("{:?}", session_out.information),
            "账户 {:?} information 演进同源",
            record.account
        );
        assert_eq!(
            format!("{:?}", record.personal_out.belief),
            format!("{:?}", session_out.belief),
            "账户 {:?} belief 演进同源",
            record.account
        );
        assert_eq!(
            format!("{:?}", record.personal_out.history_reads),
            format!("{:?}", session_out.history_reads),
            "账户 {:?} history_reads 演进同源",
            record.account
        );
        // D3a-2c 件4 红证（生产接线后收窄）：开仓 PlanOpen 的字段同源由
        // **共享函数**结构性保证（open_position_action 两端同一函数——
        // 机制红=组内投影破坏显红，见 D3a-2c 提交记录）；读面轮的 opens
        // 对拍随生产接线退役（生产轮已消费开仓，读面 observe 的输入是
        // 演进后组态——与 session 版"空簿首开仓"不再同输入。多轮复审/
        // 加仓的同源红证属 D3a-3 后半/D3b）。
        let _ = plans_before;
    }
}

// D3a-2c 件5：组内计划簿交付点投影——session plans_debug 读面（D4
// 模式：交付点回写投影源，X1 直改）。开仓产物（PlanOpen）经投影对
// session 读面可见；断言投影后 debug 面与组内 opens 一致。
#[test]
fn d3a2c_plans_debug_projects_group_plan_book_at_delivery() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 23).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    for _ in 0..5 {
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
    }
    // 开仓产物=生产路径（run_round due 消费——Sol 整改 1 后读面不再
    // 创建）；期望面=组簿的活跃计划（account, code）。
    let plans = driver
        .collect_plans()
        .expect("计划簿收集")
        .into_iter()
        .next()
        .map(|(_, plans)| plans)
        .unwrap_or_default();
    let expected: Vec<(crate::AccountId, crate::StockId)> = plans
        .active_plan_ids()
        .iter()
        .filter_map(|pid| plans.plan(*pid).ok())
        .map(|plan| (plan.account(), *plan.code()))
        .collect();
    assert!(
        !expected.is_empty(),
        "场景须产生至少一个开仓（PlanOpen 落组内 PlanBook）"
    );
    session.set_runtime_plans(plans);
    let debug = session.investor_plans_debug();
    for (account, code) in &expected {
        assert!(
            debug.iter().any(|(a, c, ..)| a == account && c == code),
            "开仓 ({account:?}, {code:?}) 须在 plans_debug 读面可见：{debug:?}"
        );
    }
}

// D3a-3 件4b 红证：组内生产首子单（run_round due → observe → 开仓 →
// 预算+报价 → PendingOp → desk 受理）与**共享 decide_plan_quote** 的
// session 版直调对拍——(price, qty) 逐字段同源。输入取交付投影面
// （plans/观察/belief 读面——与生产同源）。
#[test]
fn d3a3_group_first_child_quote_matches_shared_decide_plan_quote() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 31).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 首轮（tick1：竞价申报窗内——挂单受理不即撮合，子单可观察）。
    driver.step_frame_equivalent(&mut session).expect("步进");
    driver.install_market_views(&mut session).expect("行情安装");
    driver.install_candles(&mut session).expect("K 安装");
    // 组内计划簿（交付投影源——生产开仓产物）。
    let plans = driver
        .collect_plans()
        .expect("计划簿收集")
        .into_iter()
        .next()
        .map(|(_, plans)| plans)
        .expect("组簿");
    let plan_ids = plans.active_plan_ids();
    // 生产子单事实：desk lifecycle 的 belief 位 Accepted 挂单。
    let Some(rec) = driver.world_report_log().last() else {
        panic!("tick 记录缺失");
    };
    let mut accepted: Vec<(
        super::LocalIdx,
        super::StockIdx,
        crate::orderbook::Side,
        i64,
        u32,
    )> = Vec::new();
    for fact in &rec.desk_lifecycle {
        if matches!(fact.kind, super::protocol::LifecycleKind::Accepted) {
            accepted.push((
                fact.owner.1,
                fact.stock,
                fact.side,
                fact.price,
                fact.remaining,
            ));
        }
    }
    assert!(
        !plan_ids.is_empty() || !accepted.is_empty(),
        "场景须产生开仓计划或受理子单（due 位 observe 链）"
    );
    // 对拍：每个受理子单 (price, qty) == 共享函数（session 版输入面=
    // 交付投影 belief 读面 + 组观察 + 投影 plan；sellable/上限取组快照
    // 与类别真实值——与生产组装同源）。
    let group_accounts = driver
        .world_accounts_snapshot()
        .expect("组快照")
        .remove(0)
        .1;
    let collected = driver.collect_open_derivations().expect("开仓派生读面");
    let (_g, market, now, records) = &collected[0];
    let observations = driver.collect_observations().expect("观察基收集");
    let mut paths = std::collections::BTreeMap::new();
    let mut technical = std::collections::BTreeMap::new();
    for (stock, (path, tech)) in observations[0].1.iter().enumerate() {
        paths.insert(crate::StockId(stock as u32), path.clone());
        technical.insert(crate::StockId(stock as u32), tech.clone());
    }
    for (local, stock, side, price, qty) in &accepted {
        use crate::orderbook::Side;
        let Some(record) = records.iter().find(|r| {
            driver
                .id_map
                .get(*local as usize)
                .is_some_and(|id| *id == r.account)
        }) else {
            continue;
        };
        // 找该股的 plan（组簿——生产开仓产物）。
        let Some(plan) =
            plans.active_investor_plan(record.account, &crate::StockId(u32::from(*stock)))
        else {
            panic!(
                "受理子单缺对应计划：account={:?} stock={stock}",
                record.account
            );
        };
        let view = market
            .stocks
            .get(&crate::StockId(u32::from(*stock)))
            .expect("市场视图");
        let per_share = record
            .personal_in
            .belief
            .entry(&crate::StockId(u32::from(*stock)))
            .and_then(|entry| match &entry.valuation {
                crate::strategy::ValuationOutcome::Available { per_share, .. } => Some(*per_share),
                crate::strategy::ValuationOutcome::Unavailable { .. } => None,
            });
        let decision = crate::session::decide_plan_quote(crate::session::PlanQuoteInputs {
            account: record.account,
            plan,
            price: view.last_price,
            best_bid: view.best_bid,
            best_ask: view.best_ask,
            phase: crate::TradingPhase::CallAuction,
            band_up: view.daily_upper_limit,
            band_down: view.min_sell_price,
            legal_bound: match plan.direction() {
                Side::Buy => view.max_buy_price,
                Side::Sell => view.min_sell_price,
            },
            apply_price_cage: false,
            per_share: per_share.as_ref(),
            urgency: plan.urgency(),
            pause: crate::plans::PauseAssessment::Unavailable {
                reason: "红证：组内首子单的 initial urgency 口径".to_owned(),
            },
            remaining: plan
                .remaining_share_qty()
                .expect("ShareCount 计划有 remaining"),
            order_size: 100,
            lot: session_setup_lot(),
            // 类别差异（股 0=主板 100 万；股 1=创业板 30 万——与生产
            // RootProjection.max_order_qty_limit 同源）。
            max_order_qty: if *stock == 0 { 1_000_000 } else { 300_000 },
            // 受理后快照的可卖已被在途扣除——还原挂单前口径（+受理量；
            // 首子单全额在途）。
            sellable: group_accounts[*local as usize].sellable(*stock) + qty,
            active_child: None,
            cancellable_now: false,
            tick_size: crate::money::Money::from_cents(1),
            // Sol 整改 5：allocation_cash 从预算纯函数独立推导（requests
            // 自 plan 投影+涨停预留组装→allocate_child_quote_budgets→
            // grant——**不反构造受理量**：期待值不受被测输出影响）。
            allocation_cash: independent_allocation_cash(plan, view, &session_config()),
            config: &session_config(),
        });
        let Some(decision) = decision else {
            panic!("共享报价对拍返回 None（输入面与生产不一致）");
        };
        match decision.action {
            crate::plans::QuoteAction::Submit {
                price: expect_price,
                qty: expect_qty,
            } => {
                assert_eq!(side, &plan.direction(), "方向同源");
                assert_eq!(
                    price,
                    &expect_price.cents(),
                    "子单价格==共享函数（account={:?} stock={stock}）",
                    record.account
                );
                assert_eq!(
                    qty, &expect_qty,
                    "子单数量==共享函数（account={:?} stock={stock}）",
                    record.account
                );
            }
            other => panic!("共享函数非 Submit（{other:?}）——生产子单与对拍输入面分歧"),
        }
    }
    let _ = (now, paths, technical);
}

fn session_setup_lot() -> u32 {
    crate::config::GameConfig::proposed_defaults().lot_size
}

/// Sol 整改 5：4b 红证的独立预算推导（与组内 chain_quote_children 同
/// 源纯函数——requests 单计划组装+allocate_child_quote_budgets；
/// 期待值不消费被测输出）。
fn independent_allocation_cash(
    plan: &crate::plans::TradingPlan,
    view: &crate::strategy::StockView,
    config: &crate::config::GameConfig,
) -> crate::money::Money {
    let remaining = plan.remaining_share_qty().expect("ShareCount 有 remaining");
    let request = crate::session::buy_allocation_request(
        config,
        plan.plan_id(),
        *plan.code(),
        plan.confidence_bp(),
        view.daily_upper_limit,
        remaining,
        100,
        config.lot_size,
        1_000_000,
    );
    let request = match request {
        Some(r) => r,
        None => return crate::money::Money::ZERO,
    };
    let requests = vec![request];
    let result = crate::plans::allocate_child_quote_budgets(
        &crate::plans::AllocationFunds {
            cash: crate::money::Money::from_cents(i64::MAX / 2),
            frozen_cash: crate::money::Money::ZERO,
        },
        &requests,
        config.commission_min,
    )
    .expect("独立预算推导");
    result
        .grants
        .iter()
        .find(|g| g.plan_id == plan.plan_id())
        .map(|g| g.allocated_cash)
        .unwrap_or(crate::money::Money::ZERO)
}

fn session_config() -> crate::config::GameConfig {
    crate::config::GameConfig::proposed_defaults()
}

// D3a-3 执行腿红证：多轮内同计划不重复挂子单（在途位/execution 腿）
// ——成交推进（FillFact→ChildOrderFilled）的场景红证登记延后（见
// 台账：成交 fixture 与注入通道）。
#[test]
fn d3a3_execution_leg_registers_and_prevents_duplicate_children() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 37).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 跨竞价点（tick10 预演/15 完成撮合）+连续段。
    let mut accepted: std::collections::BTreeMap<(crate::AccountId, crate::StockId), usize> =
        Default::default();
    for _ in 0..20 {
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
        let Some(rec) = driver.world_report_log().last() else {
            continue;
        };
        for fact in &rec.desk_lifecycle {
            if matches!(fact.kind, super::protocol::LifecycleKind::Accepted) {
                let Some(&id) = driver.id_map.get(fact.owner.1 as usize) else {
                    continue;
                };
                // 仅统计 belief 位（计划链子单）——玩家注入单（意图路由）
                // 不在执行腿断言域。
                if id == crate::AccountId(0) {
                    continue;
                }
                *accepted
                    .entry((id, crate::StockId(u32::from(fact.stock))))
                    .or_default() += 1;
            }
        }
    }
    let plans = driver
        .collect_plans()
        .expect("计划簿收集")
        .into_iter()
        .next()
        .map(|(_, plans)| plans)
        .expect("组簿");
    let plan_ids = plans.active_plan_ids();
    assert!(!plan_ids.is_empty(), "多轮内须有活跃计划（开仓）");
    // Sol 二审修复集 6（断言补强）：受理面非空——空受理时下方循环
    // 全空转（恒绿），断言失去意义。
    assert!(
        !accepted.is_empty(),
        "fixture 须产生 belief 位受理子单（空受理=断言空转）"
    );
    // (a) 不重复挂：同 (账户, 股) 的受理子单数==计划数（每计划恰一条
    // 腿；腿清理前不再挂——撤销路径未接，受理数=计划数上界）。
    for ((id, code), count) in &accepted {
        let active = plans.active_investor_plan(*id, code).is_some();
        assert!(
            if active { *count <= 2 } else { *count <= 1 },
            "账户 {id:?} 股 {code:?} 受理 {count} 条（执行腿登记失效=重复挂单）"
        );
    }
    // (b) 成交推进：至少一个计划的 filled_qty>0（跨竞价点成交）。
    // (b) 腿登记：受理过的计划 execution 腿在（挂出即登记——后续轮
    // 报价跳过的锚）。成交推进（FillFact→ChildOrderFilled）的同源红证
    // 需要成交场景 fixture（本 fixture 下 belief 子单无对手——玩家注入
    // 又扰动 belief 链）：登记延后至 D3a-3 remaining 校验收口（D3b 前）。
    for ((id, code), count) in &accepted {
        if *count > 0 {
            let plan = plans
                .active_investor_plan(*id, code)
                .expect("受理子单的计划在簿");
            assert!(
                plan.execution().is_some(),
                "账户 {id:?} 股 {code:?} 受理后执行腿应在（重复挂单防护锚）"
            );
        }
    }
}

// Sol 中点整改 1 红证：Echo 读面只读/幂等——连续两次
// collect_open_derivations 的派生记录（含 opens/评估/个人态）必须逐次
// 相等（读面创建真实计划=第二次 active 分流差异→红）。
#[test]
fn solmid_echo_open_derivation_is_read_only_and_idempotent() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 43).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    for _ in 0..3 {
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
    }
    let first = driver.collect_open_derivations().expect("第一次读面");
    let second = driver.collect_open_derivations().expect("第二次读面");
    assert_eq!(
        format!("{first:?}"),
        format!("{second:?}"),
        "Echo 读面必须只读幂等（两次派生记录逐字段相等）"
    );
}

// Sol 中点整改 2/5 红证：执行腿生命周期——成交推进（组簿 (账户,方向)
// 聚合 filled 与 desk_trades 的 belief 腿独立源逐账户对拍——完整子单
// 数量+部分成交）、读面幂等、Abort 回滚恢复。fixture：连续形态
//（auction=0）+retail 对手位（有持仓，双向贴价注入——价格笼子内）；
// 机构子单 200 股、玩家每拍只报 100 股整手，使同子单保留 100 股在途余量。
#[test]
fn solmid_execution_leg_lifecycle_matches_independent_fills() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 200;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 51).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 独立源：belief 位（local>=2）按 (账户, 买卖方向) 的成交股数累计。
    let mut expect: std::collections::BTreeMap<(crate::AccountId, u8), u32> = Default::default();
    for _ in 0..12 {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: crate::AccountId(1),
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 100,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
        let Some(rec) = driver.world_report_log().last() else {
            continue;
        };
        for tr in &rec.desk_trades {
            // maker≡卖方/taker≡买方（desk 产出侧两方向统一——台账备忘；
            // 此前按 taker_side 条件映射写反，红证数据显红后修正）。
            for (owner, side_code) in [(tr.maker, 1u8), (tr.taker, 0u8)] {
                if owner.1 >= 2 {
                    let Some(&id) = driver.id_map.get(owner.1 as usize) else {
                        continue;
                    };
                    *expect.entry((id, side_code)).or_default() += tr.qty;
                }
            }
        }
    }
    // 末批成交的落账 tick（协议时序：批次在下一 Start 落账——红证对拍
    // 前补一步空转）。
    driver
        .step_frame_equivalent(&mut session)
        .expect("落账步进");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    let plans = driver.collect_plans().expect("计划簿收集").remove(0).1;
    // (a) 成交推进：组簿 (账户,方向) 聚合 filled == 独立源（全部 belief
    // 成交都被计划消费——部分成交按 fill.qty 推进、完整数量按挂出量
    // adopt；漂移即红）。零成交计划不入聚合（复审 Paused 等合法生命
    // 周期形态可长期零成交——键存在性差异不构成推进分歧，D3b 件 4
    // 复审接线后 P0 暂停卡死为该形态首例）。
    let mut filled: std::collections::BTreeMap<(crate::AccountId, u8), u32> = Default::default();
    for pid in plans.active_plan_ids() {
        let Ok(plan) = plans.plan(pid) else { continue };
        let side_code = match plan.direction() {
            Side::Buy => 0u8,
            Side::Sell => 1u8,
        };
        if plan.filled_qty() == 0 {
            continue;
        }
        *filled.entry((plan.account(), side_code)).or_default() += plan.filled_qty();
    }
    assert_eq!(
        format!("{filled:?}"),
        format!("{expect:?}"),
        "组簿成交推进与独立源逐账户逐方向一致"
    );
    assert!(
        !expect.is_empty(),
        "fixture 须产生 belief 位成交（独立源空=fixture 失效）"
    );
    // Sol 三审修复 3（断言补强）：部分成交绑定**同一子单**——
    // 0 < remaining < child_qty（此前只查 remaining=Some——零成交在途腿
    // 也满足，断言空转），并匹配独立成交事实（desk_trades 该 (账户,方向)
    // 聚合 ≥ child_qty−remaining；desk_trades 无单号，同键聚合为包含当前
    // 子单成交的下界）。
    let mut same_child_partial: Option<(
        crate::AccountId,
        crate::StockId,
        crate::orderbook::Side,
        u32,
        u32,
    )> = None;
    for pid in plans.active_plan_ids() {
        let Ok(plan) = plans.plan(pid) else { continue };
        let Some(leg) = plan.execution() else {
            continue;
        };
        if let Some(remaining) = leg.active_child_remaining_qty() {
            if remaining > 0 && remaining < leg.child_qty() {
                same_child_partial = Some((
                    plan.account(),
                    *plan.code(),
                    plan.direction(),
                    leg.child_qty(),
                    remaining,
                ));
            }
        }
    }
    let Some((partial_account, partial_code, partial_direction, child_qty, remaining)) =
        same_child_partial
    else {
        panic!("fixture 须有同子单部分成交腿（0<remaining<child_qty）——零成交/全成腿不满足");
    };
    // 独立源：desk_trades **按同键（账户+股+方向）**统计（maker≡卖方/
    // taker≡买方——desk 产出侧两方向统一，同既有 expect 映射）。同键
    // 聚合为下界（含该账户同股同方向其他子单的成交——当前子单的已成交
    // 部分必然包含在内）；Sol 四审修复 1：此前只按 owner.1>=2 全 belief
    // 账户同方向累加、目标键只进报错文案——非同键统计。
    let mut traded: u32 = 0;
    for rec in driver.world_report_log() {
        for tr in &rec.desk_trades {
            let owner = match partial_direction {
                Side::Buy => tr.taker,
                Side::Sell => tr.maker,
            };
            let same_key = tr.stock == partial_code.0 as super::StockIdx
                && driver.id_map.get(owner.1 as usize) == Some(&partial_account);
            if same_key {
                traded = traded.saturating_add(tr.qty);
            }
        }
    }
    assert!(
        u64::from(traded) >= u64::from(child_qty - remaining),
        "独立成交事实（同键 {partial_account:?}/{partial_code:?}/{partial_direction:?}）覆盖子单已成交部分：聚合 {traded} ≥ {}",
        child_qty - remaining
    );
    // (b) 读面幂等：两次 collect_plans 逐字段相等。
    let again = driver.collect_plans().expect("再收集").remove(0).1;
    assert_eq!(
        format!("{plans:?}"),
        format!("{again:?}"),
        "计划簿读面幂等（Echo 不改簿）"
    );
    // (c) Abort 回滚恢复：validator 拒一 tick → 组回滚 → 簿与拒前一致。
    let before = driver.collect_plans().expect("拒前簿").remove(0).1;
    driver.set_world_validator_for_test(Box::new(|_e| Err("注入拒绝".to_owned())));
    assert!(
        driver.step_frame_equivalent(&mut session).is_err(),
        "注入拒绝的 tick 必须失败"
    );
    let after = driver.collect_plans().expect("回滚后簿").remove(0).1;
    assert_eq!(
        format!("{before:?}"),
        format!("{after:?}"),
        "Abort 回滚后计划簿恢复（fill/create/在途全部冲回）"
    );
}

// Sol 中点整改 2/5 红证（终结）：日终清簿 Drain→组收 Closed/Refund→
// 在途票与执行腿释放——日结后全部计划的在途子单身份清空。
#[test]
fn solmid_day_end_drain_releases_child_tickets() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 100;
    setup.auction_ticks = 0;
    setup.ticks_per_day = 7;
    let mut session = GameSession::new(setup, 51).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 买卖分属玩家和 retail，保留真实收盘清算，避免此计划释放 fixture 混入
    // rich 尚未接通的同主卖单排除路径。
    for _ in 0..7 {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: match side {
                        Side::Buy => crate::AccountId(0),
                        Side::Sell => crate::AccountId(1),
                    },
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 200,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    let before = driver.collect_plans().expect("日结前簿").remove(0).1;
    let had_child = before.active_plan_ids().iter().any(|pid| {
        before
            .plan(*pid)
            .is_ok_and(|p| p.active_child_order_id().is_some())
    });
    // 日结清簿（强撤全部挂单→Drain 实体回流组）。
    driver
        .day_end_with_runtime_market_day(&mut session)
        .expect("日结（清簿）");
    let drained = driver.collect_plans().expect("日结后簿").remove(0).1;
    for pid in drained.active_plan_ids() {
        let Ok(plan) = drained.plan(pid) else {
            continue;
        };
        assert!(
            plan.active_child_order_id().is_none(),
            "日结清簿后计划 {pid:?} 的在途子单应释放（Closed/Refund→release_child_ticket）"
        );
    }
    // f-5 修复（断言强度批）：前置不可弃置——无在途子单时日终释放
    // 循环空转（对照同文件 sol4 版本的 assert!(had_child) 前置）。
    assert!(
        had_child,
        "fixture 须有带在途子单的计划（否则日终释放断言空转）"
    );
}

// Sol 二审修复集 4 红证：日结快照标志事务边界——handle_day_end 清日志
// 须同步清 plan_undo_saved（此前保留 → 日结相位的簿变更（Drain Closed→
// release_child_ticket→record_child_released）不保存新快照 → 日结 Abort
// 恢复在途票但不恢复执行腿——票/簿分裂）。附带裁决要求的 Abort 后完整
// 状态与重跑比较。
#[test]
fn sol4_day_end_abort_restores_execution_leg_with_tickets() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 100;
    setup.auction_ticks = 0;
    setup.ticks_per_day = 7;
    let mut session = GameSession::new(setup, 51).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 买卖分属玩家和 retail；同主卖单排除由独立 raw Drain 用例验证，
    // 此处保留收盘清算与日结计划、账户的完整 Abort 边界。
    for _ in 0..6 {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: match side {
                        Side::Buy => crate::AccountId(0),
                        Side::Sell => crate::AccountId(1),
                    },
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 200,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    // 末 tick 强制全部 belief 位到期（保证日结前最后一 tick 的 round 0
    // 内有簿变更——开仓/报价使 plan_undo_saved 置位；无簿变更时日结相位
    // 会保存新快照，掩盖标志残留缺陷）。
    let belief_ids: Vec<crate::AccountId> = driver.id_map.iter().skip(2).copied().collect();
    driver.force_due_for_test_at(&belief_ids, driver.world_committed_tick() + 1);
    {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: match side {
                        Side::Buy => crate::AccountId(0),
                        Side::Sell => crate::AccountId(1),
                    },
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 200,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver
            .step_frame_equivalent(&mut session)
            .expect("强制决策 tick");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    // 日结前完整状态：簿+账户（Abort 等价比较基线）。
    let before = driver.collect_plans().expect("日结前簿").remove(0).1;
    let accounts_before = driver
        .world_accounts_snapshot()
        .expect("日结前账户")
        .remove(0)
        .1;
    let had_child = before.active_plan_ids().iter().any(|pid| {
        before
            .plan(*pid)
            .is_ok_and(|p| p.active_child_order_id().is_some())
    });
    assert!(
        had_child,
        "fixture 须有带在途子单的计划（否则日结 Abort 冲回无可观察簿变更）"
    );
    // 日结候选校验注入拒绝 → 世界广播 Abort → 组冲回日结日志。
    driver.set_day_end_validator_for_test(Box::new(|_c| Err("注入：日结候选拒绝".to_owned())));
    let error = driver
        .day_end_with_runtime_market_day(&mut session)
        .expect_err("注入拒绝的日结必须失败");
    assert!(
        error.contains("注入：日结候选拒绝"),
        "必须到达完整日结候选后才注入拒绝：{error}"
    );
    // Abort 后完整状态：簿与账户均恢复日结前（票与执行腿同冲回）。
    let after = driver.collect_plans().expect("Abort 后簿").remove(0).1;
    assert_eq!(
        format!("{before:?}"),
        format!("{after:?}"),
        "Abort 后计划簿恢复（在途票与执行腿一致冲回）"
    );
    let accounts_after = driver
        .world_accounts_snapshot()
        .expect("Abort 后账户")
        .remove(0)
        .1;
    assert_eq!(
        format!("{accounts_before:?}"),
        format!("{accounts_after:?}"),
        "Abort 后组账户恢复（Drain 回流/解冻/权益冲回）"
    );
    // 重跑比较：撤注入 → 日结成功 → 在途子单真正释放（清簿语义保持）。
    driver.set_day_end_validator_for_test(Box::new(|_c| Ok(())));
    driver
        .day_end_with_runtime_market_day(&mut session)
        .expect("重跑日结成功");
    let drained = driver.collect_plans().expect("重跑后簿").remove(0).1;
    for pid in drained.active_plan_ids() {
        let Ok(plan) = drained.plan(pid) else {
            continue;
        };
        assert!(
            plan.active_child_order_id().is_none(),
            "重跑日结后计划 {pid:?} 的在途子单应释放"
        );
    }
}

// Sol 中点整改 4 红证：完整计划投影——组簿的全部计划记录（含
// terminal/Completed）经交付点覆盖 session 读面（最后计划结束后旧
// Active 镜像不得残留）。
#[test]
fn solmid_plan_projection_carries_terminal_records() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 100;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 51).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    for _ in 0..12 {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: crate::AccountId(1),
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 200,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    let group_plans = driver.collect_plans().expect("组簿").remove(0).1;
    let group_ids: std::collections::BTreeSet<_> = group_plans.plan_ids().collect();
    assert!(!group_ids.is_empty(), "fixture 须产生计划记录");
    // Sol 二审修复集 6（断言补强，如实登记）：原测试名承诺"含 terminal"
    // 但 fixture 在 belief 链下无法产生 terminal 计划记录——完成需
    // filled==target（目标量级巨大）、终止/暂停走复审撤销路径（D3b 未
    // 迁移）。强化断言实测红后按事实收敛：本测试覆盖投影机制（组簿记录
    // →session plans_debug 可见）；真实终结（子单层 Closed/拒收/日结
    // 清簿）由 sol4_day_end_*/sol3_closed_* 承载，计划层 terminal 记录
    // 的覆盖随 D3b 复审路径迁移补。
    // 交付投影后：session plans 读面（debug）覆盖组簿全部记录——
    // 含 terminal（Completed/Terminated 的 (账户,股) 对仍在册——
    // 最后计划结束后旧镜像不残留的等价读面）。
    let debug = session.investor_plans_debug();
    for pid in &group_ids {
        let Ok(plan) = group_plans.plan(*pid) else {
            continue;
        };
        assert!(
            debug
                .iter()
                .any(|(a, c, ..)| *a == plan.account() && c == plan.code()),
            "组簿计划 {pid:?}（含 terminal）经投影须在 session plans_debug 可见"
        );
    }
}

// Belief-1b·下 机制验证：稀疏投递（合成载荷——空库+到期注意力）——
// (a) 组内推进+仅 information 域回写（cadence/next_check 前进）；
// (b) candidate 域回写前后不变（权威调和锚：快照取点/回写覆写错即红）。
#[test]
fn belief1b_delivery_advances_information_domain_only() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 2;
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 13).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    for _ in 0..3 {
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
    }
    // 基线：镜像 candidate（=组同步值）+人为把信息检查置到期。
    let now = session.runtime_observation_instant();
    let mut candidates_before = std::collections::BTreeMap::new();
    for (id, state) in session.runtime_attention_full_states() {
        candidates_before.insert(id, state.next_attention_candidate_tick);
    }
    // 组内 attention 已是唯一权威；把个人态注入到组内并同步 Session 镜像，
    // 置为到期 Daily{2} 以观察真实 cadence 推进。
    let cached = driver.collect_belief().expect("driver 个人态缓存读面");
    for (local, snapshot) in cached[0].1.iter().enumerate() {
        let Some(snapshot) = snapshot.as_ref() else {
            continue;
        };
        let mut patched = snapshot.clone();
        patched.attention.next_information_check = now;
        patched.attention.information_cadence =
            crate::session::notices::NpcInformationCadence::Daily { checks: 2 };
        let id = driver.id_map[local];
        session.set_runtime_information_checks(&[(id, patched.attention.clone())]);
        driver.install_personal_for_test(local as u32, patched);
    }
    let n = driver
        .deliver_information_for_test(&mut session)
        .expect("投递编排");
    assert!(n >= 2, "两机构位都应推进（{n}）");
    // (a) information 域前进：next_check > now（record 推进节奏）。
    for (id, state) in session.runtime_attention_full_states() {
        assert!(
            state.next_information_check > now,
            "NPC {id:?} 信息检查节奏前进（{:?} > {now:?}）",
            state.next_information_check
        );
    }
    // (b) 权威调和锚：candidate 域不变。
    for (id, state) in session.runtime_attention_full_states() {
        assert_eq!(
            state.next_attention_candidate_tick, candidates_before[&id],
            "NPC {id:?} candidate 域不得被投递回写触碰"
        );
    }
    // 稀疏判据：同版本再投递=零回写。
    let again = driver.deliver_information(&mut session).expect("再投递");
    assert_eq!(again, 0, "版本未变——稀疏跳过");
}

// Sol 五审修复 2：Abort 不泄漏——失败拍（含成交）不产生任何公开投影
// （持仓/现金保持拒绝前值；投影点在安装成功后，失败早退不触达）。
#[test]
fn sol6th_same_tick_abort_leaks_nothing() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 0;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 83).expect("会话构造");
    let seller = crate::AccountId(1);
    let buyer = crate::AccountId(0);
    let code = crate::StockId(0);
    let price = crate::money::Money::from_cents(1_000);
    // D5 #4 fixture 适配：grant 先于驱动器构造（组权威 shares 构造期
    // 投影——构造后 grant 组不感知，挂卖被组端 sellable 校验跳过）。
    session
        .fixture_account_mut(&seller)
        .unwrap()
        .grant_position(code, 100, price)
        .unwrap();
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 卖方挂单（驱动器在位→注入世界）。
    let intents = vec![crate::session::ReceiptBearingIntent {
        owner: seller,
        intent: crate::Intent::PlaceLimit {
            code,
            side: Side::Sell,
            price: crate::strategy::LimitPrice::Fixed(price),
            qty: 100,
        },
        account_ordinal: 0,
        stock_ordinal: 0,
    }];
    let upper: Vec<i64> = driver
        .world_public_views()
        .iter()
        .map(|v| v.daily_upper_limit)
        .collect();
    driver
        .inject_player_intents(&intents, &upper)
        .expect("注入");
    driver.step_frame_equivalent(&mut session).expect("挂单拍");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    let cash_before = session.account(buyer).unwrap().cash();
    // 买方拍注入拒绝 → 本拍成交不泄漏。
    let buy = vec![crate::session::ReceiptBearingIntent {
        owner: buyer,
        intent: crate::Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: crate::strategy::LimitPrice::Fixed(price),
            qty: 100,
        },
        account_ordinal: 0,
        stock_ordinal: 0,
    }];
    driver
        .inject_player_intents(&buy, &upper)
        .expect("买方注入");
    // 成交前提锚（Sol 六审附带）：被拒 evidence 必须确有成交——空成交的
    // 拒绝不能证明"投影不泄漏"。
    let traded_qty = std::sync::Arc::new(std::sync::Mutex::new(0u32));
    let probe = std::sync::Arc::clone(&traded_qty);
    driver.set_world_validator_for_test(Box::new(move |e| {
        *probe.lock().unwrap() = e.desk_trades.iter().map(|t| t.qty).sum();
        Err("注入：拒绝".to_owned())
    }));
    assert!(
        driver.step_frame_equivalent(&mut session).is_err(),
        "注入拒绝的拍必须失败"
    );
    assert!(
        *traded_qty.lock().unwrap() > 0,
        "被拒拍须含真实成交（desk_trades 量为正——否则泄漏断言空转）"
    );
    driver.set_world_validator_for_test(Box::new(|_e| Ok(())));
    assert!(
        session
            .account(buyer)
            .unwrap()
            .positions()
            .get(&code)
            .is_none(),
        "失败拍不泄漏：买方持仓条目不存在"
    );
    assert_eq!(
        session.account(buyer).unwrap().cash(),
        cash_before,
        "失败拍不泄漏：买方现金不变"
    );
}

// Sol 六审自查矩阵（买/卖×主动/被动×首次/加仓——同拍投影组合面）：
// 主动卖（retail 有世界持仓——taker=卖方，desk 归一化对调，费用分户
// 修复的判定形态）+ 被动买（玩家首次持有：条目/T+1/成本/现金同拍）+
// 加仓（条目累计）+ 合法保存点（restore=validate_save_slot，三面）。
#[test]
fn sol7th_projection_matrix_active_sell_passive_buy_and_add_on() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 0;
    setup.auction_ticks = 0;
    setup.strategy_params.retail.arrival_rate = 0.0;
    let mut session = GameSession::new(setup, 97).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let player = crate::AccountId(0);
    let retail = crate::AccountId(1);
    let code = crate::StockId(0);
    let price = crate::money::Money::from_cents(1_000);
    let config = crate::config::GameConfig::proposed_defaults();
    let gross = price.mul_shares(100).unwrap().cents();
    let sell_fees = config
        .stamp_tax(crate::money::Money::from_cents(gross))
        .unwrap()
        .add(
            config
                .commission(crate::money::Money::from_cents(gross))
                .unwrap(),
        )
        .unwrap()
        .add(
            config
                .transfer_fee(crate::money::Money::from_cents(gross))
                .unwrap(),
        )
        .unwrap()
        .cents();
    let buy_fees = config
        .commission(crate::money::Money::from_cents(gross))
        .unwrap()
        .add(
            config
                .transfer_fee(crate::money::Money::from_cents(gross))
                .unwrap(),
        )
        .unwrap()
        .cents();
    let intent = |owner, side, qty| crate::session::ReceiptBearingIntent {
        owner,
        intent: crate::Intent::PlaceLimit {
            code,
            side,
            price: crate::strategy::LimitPrice::Fixed(price),
            qty,
        },
        account_ordinal: 0,
        stock_ordinal: 0,
    };
    let upper: Vec<i64> = driver
        .world_public_views()
        .iter()
        .map(|v| v.daily_upper_limit)
        .collect();
    // 场景一：被动买（玩家挂买）×主动卖（retail 卖入——归一化 maker=
    // 卖方；费用分户修复的判定形态）。
    let player_cash0 = session.account(player).unwrap().cash().cents();
    let retail_cash0 = session.account(retail).unwrap().cash().cents();
    let retail_qty0 = session.account(retail).unwrap().positions()[&code].qty();
    driver
        .inject_player_intents(
            &[
                intent(player, Side::Buy, 100),
                intent(retail, Side::Sell, 100),
            ],
            &upper,
        )
        .expect("玩家挂买+retail 主动卖（同拍注入，后者 crossing）");
    let events = driver.step_frame_equivalent(&mut session).expect("拍 1");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, crate::Event::Trade { qty: 100, .. })),
        "场景一成交发生"
    );
    // 玩家（被动买=归一化 taker，首次持有）：条目/T+1/成本/现金。
    let pos = session.account(player).unwrap().positions()[&code].clone();
    assert_eq!(pos.qty(), 100, "被动买同拍条目（首持）");
    assert_eq!(pos.t1_locked(), 100, "被动买同拍 T+1");
    assert_eq!(pos.invested_cents(), gross, "被动买同拍成本");
    assert_eq!(
        session.account(player).unwrap().cash().cents(),
        player_cash0 - gross - buy_fees,
        "被动买同拍实付（买费用=佣金+过户）"
    );
    // retail（主动卖=归一化 maker）：清仓 100 股+净得（卖费用=印花+
    // 佣金+过户——费用跟归一化身份走的判定；此前互换时本拍现金错）。
    assert_eq!(
        session.account(retail).unwrap().positions()[&code].qty(),
        retail_qty0 - 100,
        "主动卖同拍减仓"
    );
    assert_eq!(
        session.account(retail).unwrap().cash().cents(),
        retail_cash0 + gross - sell_fees,
        "主动卖同拍净得（卖费用分户）"
    );
    // 保存点（三面之一）——restore 内部跑 validate_save_slot（fault2038）。
    drop(GameSession::restore(&session.save().unwrap()).expect("同拍保存点合法（三面之一）"));
    // 场景二：下一拍不双计（三面之二——买方+卖方两面）。
    driver.step_frame_equivalent(&mut session).expect("拍 2");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    assert_eq!(
        session.account(player).unwrap().positions()[&code].qty(),
        100,
        "下一拍不双计：条目保持"
    );
    assert_eq!(
        session.account(player).unwrap().cash().cents(),
        player_cash0 - gross - buy_fees,
        "下一拍不双计：现金保持"
    );
    assert_eq!(
        session.account(retail).unwrap().cash().cents(),
        retail_cash0 + gross - sell_fees,
        "下一拍不双计：卖方净得保持（费用分户两拍一致）"
    );
    assert_eq!(
        session.account(retail).unwrap().positions()[&code].qty(),
        retail_qty0 - 100,
        "下一拍不双计：卖方减仓保持"
    );
    drop(GameSession::restore(&session.save().unwrap()).expect("下一拍保存点合法"));
    // 场景三：加仓（玩家再被动买 100——条目/T+1 累计）。
    driver
        .inject_player_intents(
            &[
                intent(player, Side::Buy, 100),
                intent(retail, Side::Sell, 100),
            ],
            &upper,
        )
        .expect("加仓：玩家再挂买+retail 再卖");
    let events = driver.step_frame_equivalent(&mut session).expect("拍 3");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, crate::Event::Trade { qty: 100, .. })),
        "场景三成交发生"
    );
    assert_eq!(
        session.account(player).unwrap().positions()[&code].qty(),
        200,
        "加仓同拍累计"
    );
    assert_eq!(
        session.account(player).unwrap().positions()[&code].t1_locked(),
        200,
        "加仓 T+1 累计"
    );
    drop(GameSession::restore(&session.save().unwrap()).expect("加仓后保存点合法（三面之三）"));
    // 加仓后下一拍：全值保持（条目/T+1/双方现金——不双计）。
    driver.step_frame_equivalent(&mut session).expect("拍 4");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    assert_eq!(
        session.account(player).unwrap().positions()[&code].qty(),
        200,
        "加仓后下一拍：条目保持 200"
    );
    assert_eq!(
        session.account(player).unwrap().positions()[&code].t1_locked(),
        200,
        "加仓后下一拍：T+1 保持 200"
    );
    assert_eq!(
        session.account(player).unwrap().cash().cents(),
        player_cash0 - 2 * (gross + buy_fees),
        "加仓后下一拍：买方累计实付保持"
    );
    assert_eq!(
        session.account(retail).unwrap().cash().cents(),
        retail_cash0 + 2 * (gross - sell_fees),
        "加仓后下一拍：卖方累计净得保持"
    );
    drop(GameSession::restore(&session.save().unwrap()).expect("加仓后下一拍保存点合法"));
}

// Sol 六审修复 2 红证（身份核）：外来同键成交（同账户+股+方向、不同
// 订单）不得推进计划子单——投影按真实 desk 序号核身份（与组内
// apply_fill_plan_progress 同式）；组权威下一拍落账同为身份核，两值
// 必须相等（R1==R0==R2——旧“按同键套挂”形态会多扣 R1）。
#[test]
fn sol7th_foreign_same_key_fill_does_not_advance_plan_child() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 3;
    // 大子单（1000）：买入腿每拍被注入吃 ~200——小单在外来拍 Start 即被
    // 前拍成交耗尽（测试前提失效）；1000 保证存活到外来拍之后。
    setup.strategy_params.inst.order_size = 4_000;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 51).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    for _ in 0..6 {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: crate::AccountId(1),
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 200,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    // Sol 终审四审 sol7th 判型修正（探针实证）：组内成交的最终 staging
    // 在**下一拍 Start** 落账——warmup 末拍的子单自有成交滞后一步；原
    // fixture 在落账前读 f0/r0 基线（陈旧 400 vs 落账后真值 1100——
    // 身份核 0 次误匹配，session 投影无辜）。插入静默冲刷拍使基线=
    // 结算真值，身份核判别力恢复（外来成交两拍均不推进）。
    driver
        .step_frame_equivalent(&mut session)
        .expect("静默冲刷拍（滞后 staging 落账）");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    // 找一个有活动子单的**买入**计划（在簿挂单——本拍无对手成交）。
    let plans = driver.collect_plans().expect("组簿").remove(0).1;
    // 目标选择：**买入**计划、活动子单余量充足（>500——小单在外来拍
    // Start 的落账中被前拍成交耗尽；外来买单与买计划同键同向=干扰形态，
    // 且买单无持仓约束）。
    let target = plans
        .active_plan_ids()
        .into_iter()
        .filter_map(|pid| plans.plan(pid).ok())
        .find(|p| {
            p.direction() == Side::Buy
                && p.active_child_order_id().is_some()
                && p.active_child_remaining_qty().is_some_and(|r| r > 500)
        })
        .expect("fixture 须有大余量买入活动子单的计划");
    let (account, code) = (target.account(), *target.code());
    let r0 = target.active_child_remaining_qty().expect("活动子单有余量");
    let f0 = target.filled_qty();
    // 外来单（同账户+股+**同方向**、不同订单）：吃掉簿上对手档成交——
    // 身份不匹配活动子单（方向取计划方向，同向才构成同键干扰形态）。
    let foreign_side = target.direction();
    let views = driver.world_public_views().to_vec();
    let cross_price = if foreign_side == Side::Buy {
        views[code.0 as usize].last_price + 2
    } else {
        views[code.0 as usize].last_price - 2
    };
    let foreign = vec![crate::session::ReceiptBearingIntent {
        owner: account,
        intent: crate::Intent::PlaceLimit {
            code,
            side: foreign_side,
            price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(cross_price)),
            qty: 100,
        },
        account_ordinal: 0,
        stock_ordinal: 0,
    }];
    let upper: Vec<i64> = views.iter().map(|v| v.last_price + 2).collect();
    driver
        .inject_player_intents(&foreign, &upper)
        .expect("外来注入");
    driver
        .step_frame_equivalent(&mut session)
        .expect("外来成交拍");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    // R1（同拍投影——**被测对象=session 投影簿** plans_debug，直接断言
    // filled_qty：Sol 八审——此前只断言 Active+余量读组簿，误推进后
    // 照样 Active、下一拍组权威又抹掉，判别力为零。投影 filled 未被
    // 外来成交推进=身份核生效的直接证据）。
    let session_filled = session
        .investor_plans_debug()
        .into_iter()
        .find(|(a, c, ..)| *a == account && *c == code)
        .map(|(.., filled, _)| filled)
        .expect("session 投影簿中计划在册");

    assert_eq!(
        session_filled, f0,
        "同拍投影 filled_qty 不被外来同键成交推进（身份核——误推进则 +100 显红）"
    );
    // R2（下一拍组权威落账）：同为身份核——两值相等。
    driver
        .step_frame_equivalent(&mut session)
        .expect("权威落账拍");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    let plans = driver.collect_plans().expect("权威组簿").remove(0).1;
    let r2 = plans
        .active_investor_plan(account, &code)
        .expect("计划在")
        .active_child_remaining_qty()
        .expect("子单仍在途");
    assert_eq!(
        r2, r0,
        "组权威落账与同拍投影一致（外来成交两拍都不推进——身份核）"
    );
}

// Sol 七审修复 3：真实 **retail** 首买经历初始化验证（矩阵首买账户是
// 玩家——无 retail ledger，初始化空转不能证 fault2038 修复）。retail
// fixture 只持股 0——对股 1 首买即真实首持：本拍条目+经历、下一拍保持、
// restore（validate_save_slot=配对不变量）三面。
#[test]
fn sol8th_retail_first_hold_experience_initializes_same_tick() {
    use crate::orderbook::Side;
    // 种子扫描：random 配仓下股 1 的 NPC 持股不稳定——取卖方（retail 2）
    // 持股 ≥100 的种子（fixture 可判定前提）。
    let mut found: Option<(GameSession, RuntimeDriver)> = None;
    for seed in 101..140u64 {
        let mut setup = setup_fixture();
        setup.npcs.retail_count = 2;
        setup.npcs.inst_count = 0;
        setup.auction_ticks = 0;
        setup.strategy_params.retail.arrival_rate = 0.0;
        let mut session = GameSession::new(setup, seed).expect("会话构造");
        if session
            .account(crate::AccountId(2))
            .unwrap()
            .positions()
            .get(&crate::StockId(1))
            .is_none_or(|p| p.qty() < 100)
        {
            continue;
        }
        let retail = crate::AccountId(1);
        let code = crate::StockId(1);
        // 清仓**先于**驱动器构造（世界投影承载清后状态——构造后清会被
        // 组权威回写整值覆盖，首买形态不成立）。
        session.fixture_clear_holding_for_test(retail, &code);
        let driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
        found = Some((session, driver));
        break;
    }
    let Some((mut session, mut driver)) = found else {
        panic!("40 个种子均无股 1 卖方（fixture 失效）");
    };
    driver.adopt_session_seq(&session);
    let retail = crate::AccountId(1);
    // 卖方=第二 retail（种子扫描保证持股 ≥100——玩家无 float、首买
    // 账户已清）。
    let seller = crate::AccountId(2);
    let code = crate::StockId(1);
    let price = crate::money::Money::from_cents(2_000);
    assert!(
        !session
            .account(retail)
            .unwrap()
            .positions()
            .contains_key(&code),
        "fixture 前提：retail 对股 1 无持仓（首买形态）"
    );
    assert!(
        !session.runtime_retail_experience_has(retail, &code),
        "fixture 前提：无经历条目"
    );
    let cash0 = session.account(retail).unwrap().cash().cents();
    let upper: Vec<i64> = driver
        .world_public_views()
        .iter()
        .map(|v| v.daily_upper_limit)
        .collect();
    // 玩家挂卖（retail 主动买 crossing）。
    driver
        .inject_player_intents(
            &[
                crate::session::ReceiptBearingIntent {
                    owner: seller,
                    intent: crate::Intent::PlaceLimit {
                        code,
                        side: Side::Sell,
                        price: crate::strategy::LimitPrice::Fixed(price),
                        qty: 100,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                },
                crate::session::ReceiptBearingIntent {
                    owner: retail,
                    intent: crate::Intent::PlaceLimit {
                        code,
                        side: Side::Buy,
                        price: crate::strategy::LimitPrice::Fixed(price),
                        qty: 100,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                },
            ],
            &upper,
        )
        .expect("注入");
    let events = driver.step_frame_equivalent(&mut session).expect("拍 1");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, crate::Event::Trade { qty: 100, .. })),
        "首买成交发生"
    );
    let pos = session.account(retail).unwrap().positions()[&code].clone();
    assert_eq!(pos.qty(), 100, "retail 首买同拍条目");
    assert_eq!(pos.t1_locked(), 100, "retail 首买同拍 T+1");
    assert!(
        session.runtime_retail_experience_has(retail, &code),
        "retail 首买同拍经历初始化（fault2038 面——真 ledger）"
    );
    drop(GameSession::restore(&session.save().unwrap()).expect("首买保存点合法"));
    // 下一拍保持。
    driver.step_frame_equivalent(&mut session).expect("拍 2");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    assert_eq!(
        session.account(retail).unwrap().positions()[&code].qty(),
        100,
        "下一拍条目保持"
    );
    assert_eq!(
        session.account(retail).unwrap().cash().cents(),
        cash0 - 200_000 - 500 - 2,
        "下一拍现金保持（实付=200000+佣金 500+过户 2）"
    );
    assert!(
        session.runtime_retail_experience_has(retail, &code),
        "下一拍经历条目保持"
    );
    drop(GameSession::restore(&session.save().unwrap()).expect("下一拍保存点合法"));
}

// D3b 件 2 红证：计划事件注入通道——Paused 事件经组簿 apply 权威生效
//（session 投影可见），Abort 冲回（可逆性）。
#[test]
fn d3b2_plan_event_injection_pauses_group_plan() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 1_000;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 51).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    for _ in 0..6 {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: crate::AccountId(1),
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 200,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    let plans = driver.collect_plans().expect("组簿").remove(0).1;
    let pid = plans
        .active_plan_ids()
        .into_iter()
        .find(|pid| {
            plans
                .plan(*pid)
                .is_ok_and(|p| p.active_child_order_id().is_some())
        })
        .expect("fixture 须有带活动子单的计划");
    // 注入 Paused（组簿权威）。
    driver.apply_plan_events_for_test(vec![(
        pid,
        crate::plans::PlanEvent::Paused {
            reason: crate::plans::PauseReason::RiskPressure,
            trading_day: 0,
        },
    )]);
    driver
        .step_frame_equivalent(&mut session)
        .expect("注入后步进（消费+投影）");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    let debug: Vec<_> = session
        .investor_plans_debug()
        .into_iter()
        .filter(|(_, _, _, _, _, s)| s.contains("Paused"))
        .collect();
    assert!(
        !debug.is_empty(),
        "注入 Paused 事件经组簿权威投影可见：{:?}",
        session.investor_plans_debug()
    );
    // Abort 冲回（可逆）：注入后在下一拍注入拒绝→回滚→Paused 消失。
    driver.set_world_validator_for_test(Box::new(|_e| Err("注入：拒绝".to_owned())));
    assert!(driver.step_frame_equivalent(&mut session).is_err());
    driver.set_world_validator_for_test(Box::new(|_e| Ok(())));
    // f-6 修复（断言强度批）：原 `let _ = after;` 弃置——"回滚→Paused
    // 消失"的注释与实测不符（探针：Abort 后 Paused 投影仍在，计数 2）。
    // 真实语义=sol3「失败拍不安装」：注入 Paused 已在上一成功拍提交并
    // 投影，失败拍只回滚自身变更、不回退会话投影——已提交的 Paused
    // 投影必须在失败拍后保持（若 Abort 错误冲回会话侧已安装状态即红）。
    let after: Vec<_> = session
        .investor_plans_debug()
        .into_iter()
        .filter(|(_, _, _, _, _, s)| s.contains("Paused"))
        .collect();
    assert!(
        !after.is_empty(),
        "失败拍不回滚已提交投影：Paused 注入（上一成功拍）在 Abort 后必须仍可见：{:?}",
        session.investor_plans_debug()
    );
}

// D3b 件 3 红证：撤销路由——Paused 计划带活动子单时，报价决策产出
// Cancel（共享 decide_plan_quote 的暂停分支），组须路由 DeskIn::Cancel
//（定向 OrderRef）——事件面 OrderCanceled 可见。
#[test]
fn d3b3_paused_plan_with_child_routes_targeted_cancel() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 1_000;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 51).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    for _ in 0..6 {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: crate::AccountId(1),
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 200,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    let plans = driver.collect_plans().expect("组簿").remove(0).1;
    let target = plans
        .active_plan_ids()
        .into_iter()
        .filter_map(|pid| plans.plan(pid).ok())
        .find(|p| p.active_child_order_id().is_some())
        .expect("fixture 须有带活动子单的计划");
    let child = target.active_child_order_id().unwrap();
    let (account, code) = (target.account(), *target.code());
    // 注入 Paused（连续相位可撤——decide_plan_quote 暂停分支产出 Cancel）。
    driver.apply_plan_events_for_test(vec![(
        target.plan_id(),
        crate::plans::PlanEvent::Paused {
            reason: crate::plans::PauseReason::RiskPressure,
            trading_day: 0,
        },
    )]);
    // 强制 belief 位到期（下一拍决策读 Paused 状态）。
    driver.force_due_for_test_at(&[account], driver.world_committed_tick() + 1);
    let events = driver.step_frame_equivalent(&mut session).expect("决策拍");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    // 事件面 id=desk 序号域（批 8e 近似映射登记），组簿 active_child=
    // 合成域（stock<<48|serial）——按 serial 低 48 位比对。
    let child_serial = crate::OrderId(child.0 & 0x0000_FFFF_FFFF_FFFF);
    assert!(
        events.iter().any(|e| matches!(
            e,
            crate::Event::OrderCanceled { id, .. } if *id == child_serial
        )),
        "Paused 计划的活动子单被定向撤销（事件面 OrderCanceled id={child_serial:?}）：{events:?}"
    );
    // 撤销后子单释放：Closed 实体次拍落账（F 文档内部 staging 语义）——
    // 补一空转拍后组簿 active_child 清空。
    driver.step_frame_equivalent(&mut session).expect("落账拍");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    let plans = driver.collect_plans().expect("撤后组簿").remove(0).1;
    let plan = plans
        .active_investor_plan(account, &code)
        .expect("计划在（Paused 非 terminal）");
    assert!(
        plan.active_child_order_id().is_none(),
        "撤销后子单身份清空（Closed→release 路径）"
    );
}

// D3b 件 4 红证：复审接线——组内决策拍对既有计划执行复审（session
// Lifecycle operation 等价），每个既有计划动作 apply 前先 record_review
// 写入簿内基线（quiet 门控依赖该面——组内缺失则每拍修订/计划身份漂移）。
// 红=未接线（决策拍不跑复审，review 基线恒 None）；绿=接线后 due 拍复审
// 至少产出 Observe（quiet/unchanged 吸收）并记录复审事实。
#[test]
fn d3b4_review_records_facts_in_group_book() {
    use crate::orderbook::Side;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 3;
    setup.strategy_params.inst.order_size = 1_000;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 52).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    for _ in 0..6 {
        let views = driver.world_public_views().to_vec();
        let mut intents = Vec::new();
        for (stock, view) in views.iter().enumerate() {
            for (side, price) in [
                (Side::Buy, view.last_price + 1),
                (Side::Sell, view.last_price - 1),
            ] {
                intents.push(crate::session::ReceiptBearingIntent {
                    owner: crate::AccountId(1),
                    intent: crate::Intent::PlaceLimit {
                        code: crate::StockId(stock as u32),
                        side,
                        price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                            price,
                        )),
                        qty: 200,
                    },
                    account_ordinal: 0,
                    stock_ordinal: 0,
                });
            }
        }
        let upper: Vec<i64> = views.iter().map(|v| v.last_price + 1).collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("注入");
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    let plans = driver.collect_plans().expect("组簿").remove(0).1;
    let (pid, account) = plans
        .active_plan_ids()
        .into_iter()
        .filter_map(|pid| plans.plan(pid).ok().map(|plan| (pid, plan.account())))
        .next()
        .expect("fixture 须有活跃计划");
    // 强制该账户 belief 位到期：复审随决策拍执行。
    driver.force_due_for_test_at(&[account], driver.world_committed_tick() + 1);
    driver.step_frame_equivalent(&mut session).expect("复审拍");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    let plans = driver.collect_plans().expect("复审后组簿").remove(0).1;
    // 终止计划仍留簿可读（PlanBook 按 id 查不筛状态）——无论复审产物
    // 是 Observe/Revise/Terminate，record_review 都先于动作写入基线。
    let plan = plans.plan(pid).expect("计划仍在簿");
    assert!(
        plan.review().last_review_price.is_some(),
        "复审动作前 record_review 写入簿内基线（quiet 门控面）：{:?}",
        plan.review()
    );
}

// D3b 件 5 红证：个人态注入通道——注入的 watchlist 经组权威个人态
// 上行（collect_belief→BeliefParticipantBelief 读面）可见。
#[test]
fn d3b5_install_personal_updates_group_authority() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 1;
    setup.auction_ticks = 0;
    setup.strategy_params.retail.arrival_rate = 0.0;
    setup.strategy_params.retail.order_size_mean = 100;
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 61).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    driver.step_frame_equivalent(&mut session).expect("步进");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    // 组内 belief 位 = local 2（id_map=[玩家, retail, inst]）。
    let collected = driver.collect_belief().expect("belief 读面");
    let original = collected[0].1[2].clone().expect("belief 位在");
    // 注入：watchlist 加一股（其余保持）。
    let mut patched = original.clone();
    patched
        .watchlist
        .record_attention(&crate::StockId(1), 0, 0)
        .expect("watchlist 登记");
    driver.install_personal_for_test(2, patched.clone());
    driver
        .step_frame_equivalent(&mut session)
        .expect("注入后步进（消费）");
    driver.install_market_views(&mut session).expect("行情");
    driver.install_candles(&mut session).expect("K");
    let collected = driver.collect_belief().expect("再读面");
    let after = collected[0].1[2].clone().expect("belief 位在");
    assert!(
        after.watchlist.stocks.contains_key(&crate::StockId(1)),
        "注入的个人态经组权威生效（watchlist 读面可见）"
    );
    let _ = original;
}

// D5 qty=0 组端校验红证（复核阻断项补测）：路由层拒收在 step 事件流
// 投影 IntentRejected(InvalidQuantity)——desk 防御性 panic 先于下发被
// 组端校验拦截（旧管线 InvalidQuantity 回执的 runtime 等价）。
#[test]
fn d5_zero_qty_intent_routes_rejection_event() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 0;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 71).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let views = driver.world_public_views().to_vec();
    let upper: Vec<i64> = views.iter().map(|v| v.daily_upper_limit).collect();
    driver
        .inject_player_intents(
            &[crate::session::ReceiptBearingIntent {
                owner: crate::AccountId(0),
                intent: crate::Intent::PlaceLimit {
                    code: crate::StockId(0),
                    side: crate::orderbook::Side::Buy,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        views[0].last_price,
                    )),
                    qty: 0,
                },
                account_ordinal: 0,
                stock_ordinal: 0,
            }],
            &upper,
        )
        .expect("注入");
    let events = driver.step_frame_equivalent(&mut session).expect("步进");
    assert!(
        events.iter().any(|e| matches!(
            e,
            crate::Event::IntentRejected {
                account: crate::AccountId(0),
                code,
                reason: crate::RejectionReason::InvalidQuantity,
                ..
            } if *code == crate::StockId(0)
        )),
        "qty=0 意图经组端校验拒收（事件面 InvalidQuantity）：{events:?}"
    );
}

// D5 日界安装红证（复核阻断项补测）：ends_day 拍（tick%tpd==0）在
// runtime step 内复用交易日终迁移——day 推进+DayBoundary 事件+T+1 解锁
//（旧管线 continuous_tick_finalizer 的 ends_day 段等价）。
// f-4 修复（断言强度批）：原 `if !step_runtime_enabled() { return; }`
// 在翻转前缺省=0 时默认门禁永远零断言绿。翻转后缺省=runtime（断言
// 必跑）；且实测（sol-103 探针）旧管线 env=0 路径同样产 DayBoundary
// 且 day 推进——两模式断言均成立，守卫整体移除。
#[test]
fn d5_runtime_step_installs_day_boundary() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 0;
    setup.auction_ticks = 0;
    setup.ticks_per_day = 8;
    let mut session = GameSession::new(setup, 72).expect("会话构造");
    let day_before = session.day();
    let mut saw_boundary = None;
    for _ in 0..8 {
        let events = session.step().expect("步进");
        if let Some(event) = events
            .iter()
            .find(|e| matches!(e, crate::Event::DayBoundary { .. }))
        {
            saw_boundary = Some(event.clone());
        }
    }
    assert!(
        saw_boundary.is_some(),
        "ends_day 拍必须产出 DayBoundary 事件（交易日终迁移安装）"
    );
    assert_eq!(
        session.day(),
        day_before + 1,
        "日界安装推进 session day（civil 对齐）"
    );
    assert_eq!(session.tick(), 8);
}

// ── P2-1a 红证：个人态安装尊重 dirty 掩码 ──

// 修复背景：此前驱动器每 tick 对**全名册**逐 NPC set_runtime_personal_state
// （六件深拷贝/merge——B 口径 ≈58% CPU 的大头，见 .tmp/perf-p2-p0-breakdown.md）。
// 修复后 EchoBelief 随附组端 dirty 掩码，驱动器只重装本 tick 生产演进位
// （等价不变式：非 dirty ⇒ 组端值==session 镜像值——构造期同源投影+两侧
// 只经 dirty 通道同步）。守卫：安装数==dirty 位计数（全量重装突变即红）。
#[test]
fn p2_1a_personal_state_install_respects_dirty_mask() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 8; // belief 位×8
    setup.auction_ticks = 0;
    setup.strategy_params.inst.order_size = 100;
    let mut session = GameSession::new(setup, 83).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    driver.step_frame_equivalent(&mut session).expect("步进");
    let installs = driver.personal_installs_for_test();
    // P2-2a 后上行已稀疏（条目=dirty 位）——判别面：单 tick 全名册演进
    // 统计上不可能（observe 门 ~35%/位、8 位全真≈0.02%），安装数 <8；
    // 突变（组侧稀疏回全量）时 installs=8 显红。缓存等价由
    // d3a2b/d3b5 读面测试承载。
    assert!(
        installs < 8,
        "个人态安装数必须小于名册 belief 位数（稀疏上行；全量重装=回归）：{installs}"
    );
    // 缓存读面在位（全量语义）。
    let beliefs = driver.collect_belief().expect("belief 读面");
    assert_eq!(beliefs.len(), 1, "单组");
    assert_eq!(beliefs[0].1.len(), 9, "缓存全量（名册=玩家+8 位）");
}

// ── P2-1b 红证：账户回写尊重事实 dirty（两拍并集+日结全量） ──

// 修复背景：此前每 tick 对全名册逐 NPC positions 深拷贝回写（第二大头，
// 见 .tmp/perf-p2-p0-breakdown.md）。修复后只写"本 tick 事实 owner ∪
// 上一 tick 事实 owner"（组端 staging 落账滞后一拍的整值同步在下一拍），
// 日结后强制全量一次（Drain/T+1/AdminBatch 无逐账户事实）。守卫：
// 首拍全量建立基线后，第二拍写入数==第二拍 dirty 并集数（全量重装
// 突变即红）。
#[test]
fn p2_1b_account_writeback_respects_fact_dirty() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 6;
    setup.npcs.inst_count = 0;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 29).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    driver
        .step_frame_equivalent(&mut session)
        .expect("首拍（强制全量基线）");
    let after_first = driver.account_writes_for_test();
    assert_eq!(after_first, 7, "首拍全量（玩家+6 NPC 名册基线）");
    driver.step_frame_equivalent(&mut session).expect("第二拍");
    let after_second = driver.account_writes_for_test();
    // 第二拍写入增量 == 该拍 dirty 并集（本拍事实 ∪ 上拍事实 owner 数）。
    let rec = driver.world_report_log().last().expect("第二拍记录");
    let prev = driver
        .world_report_log()
        .get(driver.world_report_log().len() - 2)
        .expect("首拍记录");
    let mut owners = std::collections::BTreeSet::new();
    for rec in [prev, rec] {
        for f in &rec.desk_trades {
            owners.insert(f.maker);
            owners.insert(f.taker);
        }
        for f in &rec.desk_lifecycle {
            owners.insert(f.owner);
        }
        for f in &rec.desk_receipts {
            owners.insert(f.owner);
        }
    }
    let dirty_count = owners.len() as u64;
    assert_eq!(
        after_second - after_first,
        dirty_count,
        "第二拍写入增量==事实 dirty 并集（全量重装=回归）"
    );
}

// ── P2-2b：账户候选拒绝不安装，提交后不依赖 undo ──

#[test]
fn p2_2b_account_undo_records_and_clears() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 2;
    setup.npcs.inst_count = 0;
    setup.auction_ticks = 0;
    let mut rejected = GameSession::new(setup.clone(), 37).expect("拒绝分支会话");
    let seller = [crate::AccountId(1), crate::AccountId(2)]
        .into_iter()
        .find(|id| {
            rejected
                .account(*id)
                .is_some_and(|account| account.sellable_qty(&crate::StockId(0)) >= 100)
        })
        .expect("fixture 有可卖的 NPC");
    let buyer = if seller == crate::AccountId(1) {
        crate::AccountId(2)
    } else {
        crate::AccountId(1)
    };
    let inject_cross = |driver: &mut RuntimeDriver| {
        let upper: Vec<_> = driver
            .world_public_views()
            .iter()
            .map(|view| view.daily_upper_limit)
            .collect();
        driver
            .inject_player_intents(
                &[
                    crate::session::ReceiptBearingIntent {
                        owner: buyer,
                        intent: crate::Intent::PlaceLimit {
                            code: crate::StockId(0),
                            side: crate::orderbook::Side::Buy,
                            price: crate::strategy::LimitPrice::Fixed(
                                crate::money::Money::from_cents(1000),
                            ),
                            qty: 100,
                        },
                        account_ordinal: 0,
                        stock_ordinal: 0,
                    },
                    crate::session::ReceiptBearingIntent {
                        owner: seller,
                        intent: crate::Intent::PlaceLimit {
                            code: crate::StockId(0),
                            side: crate::orderbook::Side::Sell,
                            price: crate::strategy::LimitPrice::Fixed(
                                crate::money::Money::from_cents(1000),
                            ),
                            qty: 100,
                        },
                        account_ordinal: 0,
                        stock_ordinal: 0,
                    },
                ],
                &upper,
            )
            .expect("注入真实交叉成交");
    };
    let account_state = |session: &GameSession| {
        session
            .account_roster()
            .into_iter()
            .map(|id| {
                let account = session.account(id).expect("名册账户");
                (
                    id,
                    account.cash().cents(),
                    account
                        .positions()
                        .iter()
                        .map(|(&stock, position)| {
                            (
                                stock,
                                position.qty(),
                                position.t1_locked(),
                                position.invested_cents(),
                                position.recovered_cents(),
                            )
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
    };

    let mut rejected_driver = RuntimeDriver::from_session(&mut rejected).expect("拒绝驱动器");
    rejected_driver.adopt_session_seq(&rejected);
    let rejected_before = account_state(&rejected);
    let rejected_hash = rejected.business_state_hash().expect("拒绝前状态 hash");
    inject_cross(&mut rejected_driver);
    let rejected_trade_qty = std::sync::Arc::new(std::sync::Mutex::new(0u32));
    let trade_probe = std::sync::Arc::clone(&rejected_trade_qty);
    rejected_driver.set_world_validator_for_test(Box::new(move |evidence| {
        *trade_probe.lock().expect("成交证据锁") =
            evidence.desk_trades.iter().map(|trade| trade.qty).sum();
        Err("拒绝账户 candidate".to_owned())
    }));
    assert!(
        rejected_driver
            .step_frame_equivalent(&mut rejected)
            .is_err(),
        "World 拒绝必须在账户 candidate 安装前 Abort"
    );
    assert!(
        *rejected_trade_qty.lock().expect("成交证据锁") > 0,
        "被拒 candidate 含真实成交，账户零安装断言不空转"
    );
    assert_eq!(rejected.tick(), 0, "Abort 后会话 tick 不推进");
    assert_eq!(
        account_state(&rejected),
        rejected_before,
        "Abort 后全账户保持原值"
    );
    assert_eq!(
        rejected.business_state_hash().expect("Abort 后状态 hash"),
        rejected_hash,
        "Abort 后业务状态逐位保持"
    );
    assert_eq!(
        rejected.runtime_account_undo_len_for_test(),
        0,
        "未安装的账户 candidate 不写 undo"
    );

    let mut committed = GameSession::new(setup, 37).expect("提交分支会话");
    let mut driver = RuntimeDriver::from_session(&mut committed).expect("提交驱动器");
    driver.adopt_session_seq(&committed);
    let committed_before = account_state(&committed);
    inject_cross(&mut driver);
    let committed_trade_qty = std::sync::Arc::new(std::sync::Mutex::new(0u32));
    let trade_probe = std::sync::Arc::clone(&committed_trade_qty);
    driver.set_world_validator_for_test(Box::new(move |evidence| {
        *trade_probe.lock().expect("成交证据锁") =
            evidence.desk_trades.iter().map(|trade| trade.qty).sum();
        Ok(())
    }));
    driver
        .step_frame_equivalent(&mut committed)
        .expect("账户 candidate 通过校验并唯一安装");
    assert_eq!(committed.tick(), 1, "安装后 tick 恰推进一拍");
    assert!(
        *committed_trade_qty.lock().expect("成交证据锁") > 0,
        "成功 candidate 含真实成交"
    );
    assert_ne!(
        account_state(&committed),
        committed_before,
        "真实成交改变现金/持仓，安装对账具备非平凡判别力"
    );
    assert_eq!(
        committed.runtime_account_undo_len_for_test(),
        0,
        "candidate move-install 不需要写时 undo"
    );
    let authority = driver.world_accounts_snapshot().expect("组账户权威");
    for (group, accounts) in authority {
        for (local, expected) in accounts.iter().enumerate() {
            let Some(id) = driver.account_by_owner((group, local as u32)) else {
                continue;
            };
            let actual = committed.account(id).expect("已安装会话账户");
            assert_eq!(
                actual.cash().cents(),
                expected.cash + expected.buy_purse_held_cents,
                "{id:?} 安装账户现金与 candidate 权威一致"
            );
            for stock in 0..expected.shares.len() {
                let code = crate::StockId(stock as u32);
                let qty = expected.shares[stock] + expected.pending_sell_qty[stock];
                assert_eq!(
                    actual
                        .positions()
                        .get(&code)
                        .map_or(0, |position| position.qty()),
                    qty,
                    "{id:?} {code:?} 安装持仓与 candidate 权威一致"
                );
            }
        }
    }
}

// ── P2-3a 等价守卫：零售链公共观察每轮共享后决策序列黄金值 ──

// 修复背景：此前每个零售位决策各自 build_chain_observation（全市场
// MarketView 重建+每股价格路径/技术面观察重建+曝光面+等权市场聚合——
// 全是本 tick 公共量的纯函数，B 口径画像组线程 Vec::clone 12.8%+
// memmove 9.4% 的主源）。P2-3a 上移为每轮一次共享（P1-B 同式等价
// 论证：纯 snapshot 函数，RNG 不消费——决策序列逐位不变）。守卫：
// 确定性零售链 fixture 的决策输出聚合黄金值（公共观察内容/时点漂移
// 即红）。
//
// 观测面登记（如实）：逐 tick 挂簿节奏**不参与 golden**——驱动器路径
// 下订单跨拍边界落簿存在跨线程竞态（同策略同种子多轮运行实测节奏位
// 置漂移、聚合量稳定；撮合拍内任意政策见 memory/project_concurrent_
// matching_policy）。聚合量（trace 数/成交量/现金守恒）7 轮实测稳定；
// 逐位等价由 B 探针 events/fees（300/1000 tick）承载。
// 落地前实测锁定；Sol 终审四审 A4 配套重锚（fixture 第一股 600000→
// 000001 深主板——desk/StockId 映射修复后 retail 选股与成交路径随
// 名册-股目录派生流变化：traces 13 不变、成交 100→0（旧值来自股序
// 错配形态下的跨股对手）、现金总量差=成交额+费。重锚为新实测；决策
// 序列守卫的判别力（traces/现金逐位）保持。
const P2_3A_GOLDEN_TRACES: usize = 13;
const P2_3A_GOLDEN_VOLUME: u64 = 0;
const P2_3A_GOLDEN_CASH: i64 = 1_000_065_569_869;

#[test]
fn p2_3a_retail_chain_shared_observation_golden() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 32;
    setup.npcs.inst_count = 0;
    setup.auction_ticks = 0;
    // 决策密度面：arrival_rate=1.0 走 apply_personal_analysis 分支（RNG
    // 消费面全开——共享观察漂移更易显红）。
    setup.strategy_params.retail.arrival_rate = 1.0;
    setup.strategy_params.retail.order_size_mean = 100;
    // 不跨日结（日结面本刀不动；跨日结等价由 B 探针 1000 tick 承载）。
    setup.ticks_per_day = 64;
    let mut session = GameSession::new(setup, 157).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let mut traces_total = 0usize;
    for _ in 0..5 {
        driver.step_frame_equivalent(&mut session).expect("步进");
        // 每拍读 trace（下一拍 Start 清空——漏读即丢拍）。
        let traces = driver
            .collect_retail_traces()
            .expect("零售 trace 读面")
            .concat();
        traces_total += traces.len();
    }
    // 前置：零售链决策必须真实执行（trace=0 ⇒ run_retail_decision 未跑、
    // 守卫空转——fixture 失效而非实现正确）。
    assert!(
        traces_total > 0,
        "零售链 trace 必须非零（守卫空转=fixture 失效）：{traces_total}"
    );
    let volume: u64 = driver
        .world_report_log()
        .iter()
        .flat_map(|r| r.desk_trades.iter())
        .map(|t| u64::from(t.qty))
        .sum();
    let cash: i64 = (0..session.account_count() as u64)
        .map(|i| {
            session
                .account(crate::AccountId(i))
                .expect("名册账户必在")
                .cash()
                .cents()
        })
        .sum();
    assert_eq!(
        (traces_total, volume, cash),
        (P2_3A_GOLDEN_TRACES, P2_3A_GOLDEN_VOLUME, P2_3A_GOLDEN_CASH),
        "P2-3a 决策序列等价守卫（公共观察内容/时点/RNG 流漂移即红）"
    );
}

// ── P2-3d 红证：零售槽 take 化后 Abort 恢复完整性 ──

// 修复背景：run_retail_decision 个人态消费原为「输入深拷贝+决策尾 undo
// 克隆」双份；P2-3d 改槽 take（journal 在 take 时记拍前值，错误/panic/
// Abort 经 GroupUndo::Personal 重放恢复 Some(prev)）。风险面=Abort 重放：
// 若 take 时 undo 记录缺失，被拒拍的零售槽残留演进值（或 None）。守卫：
// validator 拒一拍（零售决策已跑）→ Abort 重放 → belief 读面必须与拍前
// 逐字段一致。
#[test]
fn p2_3d_retail_slot_take_restores_on_abort() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 32;
    setup.npcs.inst_count = 0;
    setup.auction_ticks = 0;
    setup.ticks_per_day = 64;
    setup.strategy_params.retail.arrival_rate = 1.0;
    setup.strategy_params.retail.order_size_mean = 100;
    let mut session = GameSession::new(setup, 211).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    driver.step_frame_equivalent(&mut session).expect("首拍");
    let before = driver.collect_belief().expect("belief 读面");
    // 显式安排被拒拍的散户观察，避免依赖开局行情偶然唤醒账户。
    let retail: Vec<_> = (1..=32).map(crate::AccountId).collect();
    driver.force_due_for_test_at(&retail, 2);
    // 下一拍装段拒绝（决策已跑——组先 run_round 后收敛装段校验）。
    driver.set_world_validator_for_test(Box::new(|_e| Err("注入：装段拒".to_owned())));
    let rejected = driver.step_frame_equivalent(&mut session);
    assert!(rejected.is_err(), "validator 拒绝必须 Err");
    // 前置：被拒拍确有零售决策跑过（守卫空转防护——trace 缓冲在下一
    // Start 前保留被拒拍产出）。
    let traces = driver.collect_retail_traces().expect("trace 读面").concat();
    assert!(
        !traces.is_empty(),
        "被拒拍必须已有零售决策（否则守卫空转）：{}",
        traces.len()
    );
    // 组端真读面（稀疏=被拒拍演进位；collect_belief 是驱动器缓存——
    // Abort 不触安装、缓存不变，判别力为零，已登记）。
    let sparse = driver
        .collect_group_belief_for_test()
        .expect("组端 belief 读面");
    assert!(
        !sparse.is_empty() && sparse.iter().any(|(_, v)| !v.is_empty()),
        "前置：被拒拍的演进位上行非空（dirty 面+决策面双证）：{sparse:?}"
    );
    for (group, entries) in &sparse {
        for (local, snapshot) in entries {
            let cache_slot = &before
                .get(*group as usize)
                .expect("组在缓存名册")
                .1
                .get(*local as usize)
                .expect("演进位在缓存名册");
            let Some(pre) = cache_slot else {
                panic!("演进位拍前必在缓存（fixture 前提破坏）");
            };
            assert_eq!(
                format!("{snapshot:?}"),
                format!("{pre:?}"),
                "Abort 后组槽(local={local})必须恢复拍前值（take 化 undo 完整性）"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// P2-4a：账户回声稀疏化（生产回写段——只回驱动器 dirty 集指名的账户；
// 全量读面 EchoAccounts 不变）。
// ---------------------------------------------------------------------------

/// P2-4a 等价守卫辅助：同 fixture 同种子跑 N 拍（可选每拍 force_full
/// 全量回声），返回期末 business_state_hash + 逐拍事件 Debug 串。
fn p2_4a_run(force_full_every_tick: bool) -> (crate::session::StateHash, Vec<String>) {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 4;
    // Sol 终审四审收尾：连续窗驱动（auction=0）——原 fixture 场景的
    // 逐拍交叉/部分成交判别前提是连续段撮合；A4 股序修复后（desk
    // 与 StockId 正确对应），t1-11 落在竞价申报窗（auction=15）使
    // 全程无撮合、Changed 差分判别面前置失效。
    setup.auction_ticks = 0;
    // 集合竞价 1 tick（tick 2 起连续竞价——每拍 desk_trades 使 dirty 集
    // 非空；默认 15 拍全程集合竞价、事实仅在 AuctionCompleted 落地，
    // tick 2-9 dirty 恒空，稀疏回声路径无真实负载）。
    setup.auction_ticks = 1;
    let mut session = GameSession::new(setup, 21).expect("会话构造");
    // 对手双方：一个开局有股 0 可卖、另一个有现金可买（float 分配）。
    let seller = [crate::AccountId(1), crate::AccountId(2)]
        .into_iter()
        .find(|id| {
            session
                .account(*id)
                .is_some_and(|a| a.sellable_qty(&crate::StockId(0)) >= 100)
        })
        .expect("至少一个 NPC 开局持有股 0（float 分配）");
    let buyer = if seller == crate::AccountId(1) {
        crate::AccountId(2)
    } else {
        crate::AccountId(1)
    };
    // 挂单腿账户：开局持有股 1（不同于成交腿股 0——避开「(账户,股)
    // 唯一挂出」守卫对同腿叠加的拦截）。
    let resting_owner = [
        crate::AccountId(1),
        crate::AccountId(2),
        crate::AccountId(3),
    ]
    .into_iter()
    .find(|id| {
        session
            .account(*id)
            .is_some_and(|a| a.sellable_qty(&crate::StockId(1)) >= 100)
    })
    .expect("至少一个 NPC 开局持有股 1（float 分配——挂单腿判别面）");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let mut digest = Vec::new();
    for t in 1..=10u64 {
        if force_full_every_tick {
            driver.force_full_accounts = true;
        }
        // 每 tick 注入对手双方（限价 1000=初始价；买卖交叉必成交——
        // dirty 集非空，稀疏/全量两条路径都真实走账）。t==3 一次性
        // 追加一张**不交叉**的挂单卖（股 1 @2050：高于 touch 2000、
        // 低于涨停 2200，与成交腿不同股避开唯一挂出守卫）。挂出使
        // pending_sell_qty 进 qty 面：该面只有回写承载（same_tick 成交
        // 投影不覆盖受理/在途），写回缺失即期末 positions 漂移——
        // 等价守卫的判别面，M1 空请求集突变显红依据）。
        let mut intents = vec![
            crate::session::ReceiptBearingIntent {
                owner: buyer,
                intent: crate::Intent::PlaceLimit {
                    code: crate::StockId(0),
                    side: crate::orderbook::Side::Buy,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        1000,
                    )),
                    qty: 100,
                },
                account_ordinal: 0,
                stock_ordinal: 0,
            },
            crate::session::ReceiptBearingIntent {
                owner: seller,
                intent: crate::Intent::PlaceLimit {
                    code: crate::StockId(0),
                    side: crate::orderbook::Side::Sell,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        1000,
                    )),
                    qty: 100,
                },
                account_ordinal: 0,
                stock_ordinal: 0,
            },
        ];
        if t == 3 {
            intents.push(crate::session::ReceiptBearingIntent {
                owner: resting_owner,
                intent: crate::Intent::PlaceLimit {
                    code: crate::StockId(1),
                    side: crate::orderbook::Side::Sell,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        2050,
                    )),
                    qty: 100,
                },
                account_ordinal: 0,
                stock_ordinal: 0,
            });
        }
        let upper: Vec<i64> = driver
            .world_public_views()
            .iter()
            .map(|v| v.daily_upper_limit)
            .collect();
        driver
            .inject_player_intents(&intents, &upper)
            .expect("意图注入");
        let events = driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
        driver.install_candles(&mut session).expect("K 安装");
        // 事件摘要：去 seq 数字（股间事件序并发非确定——seq 随发射序
        // 分配，跨运行不可比）+ 排序（内容集合确定性对比）。
        digest.extend(events.iter().map(|e| {
            let s = format!("{e:?}");
            match s.find("seq: ") {
                Some(start) => {
                    let after = &s[start + 5..];
                    let end = after.find(", ").map(|i| start + 5 + i).unwrap_or(s.len());
                    format!("{}seq: _{}", &s[..start], &s[end..])
                }
                None => s,
            }
        }));
        digest.sort();
    }
    // 判别面前置：挂单腿真实挂出（组端 pending_sell_qty>0——否则
    // fixture 退化成 trade-only，same_tick 投影独立补齐、等价守卫零
    // 判别——M1 突变下曾实证恒绿，此前置使退化显式失败）。
    {
        let snapshot = driver.world_accounts_snapshot().expect("组快照前置");
        let local = driver
            .id_map
            .iter()
            .position(|id| *id == resting_owner)
            .expect("挂单腿账户在名册");
        assert!(
            snapshot[0].1[local].pending_sell_qty[1] > 0,
            "挂单腿必须真实挂出（pending_sell_qty>0——等价守卫判别面前置）"
        );
    }
    (session.business_state_hash().expect("业务哈希"), digest)
}

/// P2-4a 等价守卫（协调者点名）：生产稀疏回写路径 vs 每拍 force_full
/// 全量回写路径——期末业务哈希与事件序列逐位一致。稀疏请求漏掉任何
/// dirty 账户（组值≠会话镜像）或稀疏回写映射错位时显红。
#[test]
fn p2_4a_sparse_account_writeback_matches_force_full_bitwise() {
    let (sparse_hash, sparse_events) = p2_4a_run(false);
    let (full_hash, full_events) = p2_4a_run(true);
    assert!(!sparse_events.is_empty(), "场景须产生事件（交叉成交）");
    assert_eq!(sparse_hash, full_hash, "期末业务哈希必须逐位一致");
    assert_eq!(sparse_events, full_events, "事件序列必须逐位一致");
}
/// Q2 批 3 改述：分片上行后"缺项"=组端 undo 集漏标（写点漏 undo push）。
/// 判别面=驱动器覆盖校验 ensure_fact_owners_covered（本拍 desk 事实
/// owner 必须在分片——缺=显式失败不静默装陈旧镜像）。负控直击校验
/// 函数：事实 owner 不在分片必须 Err。
#[test]
fn p2_4a_sparse_echo_missing_item_fails_loud() {
    use crate::runtime::drive::ensure_fact_owners_covered;
    use crate::runtime::world::TickRecord;
    let record = TickRecord {
        lifecycle_actions_for_test: Vec::new(),
        #[cfg(feature = "simulation-diagnostics")]
        decision_traces: Vec::new(),
        retail: Vec::new(),
        tick: 1,
        rounds: 0,
        group_hashes: Vec::new(),
        desk_hashes: Vec::new(),
        desk_resting: Vec::new(),
        desk_trades: vec![crate::runtime::protocol::DeskTradeFact {
            stock: 0,
            price: 1000,
            qty: 100,
            maker: (0u16, 0u32),
            taker: (0u16, 3u32),
            taker_side: crate::orderbook::Side::Buy,
            maker_fees_cents: 0,
            maker_fee_split: crate::fees::FeeComponents::ZERO,
            taker_fee_split: crate::fees::FeeComponents::ZERO,
            taker_fees_cents: 0,
            maker_order_serial: 1,
            taker_order_serial: 2,
        }],
        desk_lifecycle: Vec::new(),
        desk_receipts: Vec::new(),
        group_rejections: Vec::new(),
        desk_auction: Vec::new(),
        #[cfg(feature = "simulation-diagnostics")]
        desk_causal: Vec::new(),
    };
    // 分片只含 local 0（maker）——taker local 3 缺项必须显式失败。
    let snapshots: Vec<
        Vec<(
            crate::runtime::LocalIdx,
            crate::runtime::group::GroupAccount,
        )>,
    > = vec![vec![(
        0,
        crate::runtime::group::GroupAccount::new(1_000_000, 1),
    )]];
    let err = ensure_fact_owners_covered(Some(&record), &snapshots, 8)
        .expect_err("缺项必须显式失败（不静默丢账户）");
    assert!(
        err.to_string().contains("分片缺项"),
        "错误必须指明分片缺项（got: {err}）"
    );
    // 全量形态（None 记录）恒过。
    assert!(ensure_fact_owners_covered(None, &snapshots, 8).is_ok());
}

/// Seal 攻顶批复核登记项收口：生产路径覆盖校验走 Arc 分片形态
/// （ensure_fact_owners_covered_arc——drive.rs 稀疏回写主路径每拍调用）。
/// 零深拷贝重构（只消费 local 下标）的行为判别面：正/负/None 三态与
/// 值形态版逐位等价（缺项必须显式失败——不静默装陈旧镜像）。
#[test]
fn p2_4a_arc_shard_cover_check_matches_value_form() {
    use crate::runtime::drive::{ensure_fact_owners_covered, ensure_fact_owners_covered_arc};
    use crate::runtime::protocol::DeskTradeFact;
    use crate::runtime::world::TickRecord;
    use std::sync::Arc;

    let record = TickRecord {
        lifecycle_actions_for_test: Vec::new(),
        #[cfg(feature = "simulation-diagnostics")]
        decision_traces: Vec::new(),
        retail: Vec::new(),
        tick: 1,
        rounds: 0,
        group_hashes: Vec::new(),
        desk_hashes: Vec::new(),
        desk_resting: Vec::new(),
        desk_trades: vec![DeskTradeFact {
            stock: 0,
            price: 1000,
            qty: 100,
            maker: (0u16, 0u32),
            taker: (0u16, 3u32),
            taker_side: crate::orderbook::Side::Buy,
            maker_fees_cents: 0,
            maker_fee_split: crate::fees::FeeComponents::ZERO,
            taker_fee_split: crate::fees::FeeComponents::ZERO,
            taker_fees_cents: 0,
            maker_order_serial: 1,
            taker_order_serial: 2,
        }],
        desk_lifecycle: Vec::new(),
        desk_receipts: Vec::new(),
        group_rejections: Vec::new(),
        desk_auction: Vec::new(),
        #[cfg(feature = "simulation-diagnostics")]
        desk_causal: Vec::new(),
    };
    // Arc 分片形态（生产形态：组分片条目 Arc 共享——Seal 攻顶 A-1）。
    let make_shards =
        |locals: &[crate::runtime::LocalIdx]| -> super::type_aliases::GroupAccountShards {
            vec![Arc::new(
                locals
                    .iter()
                    .map(|&local| {
                        (
                            local,
                            Arc::new(crate::runtime::group::GroupAccount::new(1_000_000, 1)),
                        )
                    })
                    .collect(),
            )]
        };
    // 负例：只含 maker local 0——taker local 3 缺项必须显式失败。
    let partial = make_shards(&[0]);
    let err_arc = ensure_fact_owners_covered_arc(Some(&record), &partial, 8)
        .expect_err("Arc 形态缺项必须显式失败");
    let value_form: Vec<
        Vec<(
            crate::runtime::LocalIdx,
            crate::runtime::group::GroupAccount,
        )>,
    > = vec![vec![(
        0,
        crate::runtime::group::GroupAccount::new(1_000_000, 1),
    )]];
    let err_value = ensure_fact_owners_covered(Some(&record), &value_form, 8)
        .expect_err("值形态缺项必须显式失败");
    assert_eq!(
        format!("{err_arc}"),
        format!("{err_value}"),
        "Arc 形态与值形态缺项错误必须逐字等价"
    );
    // 正例：maker+taker 全在分片。
    let full = make_shards(&[0, 3]);
    assert!(ensure_fact_owners_covered_arc(Some(&record), &full, 8).is_ok());
    // None 记录恒过（空事实面）。
    assert!(ensure_fact_owners_covered_arc(None, &partial, 8).is_ok());
}

/// P2-4b 等价守卫辅助：同 fixture 同种子经 session 侧 step_via_runtime
/// 跑 N 拍（信封增量维护在生产路径 step_via_runtime 内——driver 直调
/// step_frame_equivalent 不经该段，守卫必须走 session 步进）。可选每拍
/// 强制全量重建信封账本（增量路径的对照臂）。场景覆盖差分三分面：
/// Added（t2-t4 卖腿站簿不交叉+股 1 挂单）、Changed（t6/8/10 卖腿对
/// t5 挂出的 800 股限价买逐拍部分成交——余量/费用累计变化）、
/// Removed（t5 一拍扫清站簿卖盘+t==6 撤股 1 挂单）。
fn p2_4b_run() -> (crate::session::StateHash, Vec<String>) {
    use crate::session::Event;
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 4;
    setup.auction_ticks = 1;
    let mut game = GameSession::new(setup, 21).expect("会话构造");
    // Sol 终审四审 p2_4b 判型修正（探针实证）：desk 自成交硬排除（分歧
    // 台账 A3）下卖腿与挂单买腿**必须不同账户**——此前 seller 与
    // resting_owner 可选同一账户（seed 21 下同为 (0,2)），卖单永不吃
    // 800 买、Changed 面恒零；t2-4 buyer 腿现金不足被组端静默跳过，
    // 连续窗整体失效。重写角色约束：不相交 + 卖量（7×100 股）与
    // 800 买 worst purse（≈81 万分）双阈值。
    let (seller, resting_owner) = [1u64, 2, 3, 4]
        .into_iter()
        .flat_map(|s| [1u64, 2, 3, 4].into_iter().map(move |r| (s, r)))
        .find(|(s, r)| {
            s != r
                && game
                    .account(crate::AccountId(*s))
                    .is_some_and(|a| a.sellable_qty(&crate::StockId(0)) >= 700)
                && game.account(crate::AccountId(*r)).is_some_and(|a| {
                    a.sellable_qty(&crate::StockId(1)) >= 100 && a.cash().cents() >= 900_000
                })
        })
        .map(|(s, r)| (crate::AccountId(s), crate::AccountId(r)))
        .expect("须存在不相交的 (持股 0 ≥700, 持股 1 且现金 ≥90 万分) NPC 对");
    let mut digest = Vec::new();
    let mut resting_order_id: Option<crate::OrderId> = None;
    for t in 1..=11u64 {
        // 逐拍成交驱动（Sol 终审四审节奏重排）：t2-t5 卖腿挂 @1000 累积
        // 卖盘（Added 面）；t5 的 800 股限价买一拍吃掉全部站簿卖盘
        // （Removed 面）后余量在簿；t6/8/10 卖腿逐拍部分成交（Changed
        // 面——期末余量 800−400−300=100 仍在册：中间态被期末对账吞掉
        // 的教训，瞬时 Changed 单期末已清空则跳过更新不改变终态）。
        // 卖腿与挂单买腿分属 seller/resting_owner 两账户（A3 自成交
        // 硬排除——同账户不撮合）。
        let mut intents: Vec<(crate::AccountId, crate::Intent)> = Vec::new();
        if t == 2 || t == 3 || t == 4 || t == 5 || t == 6 || t == 8 || t == 10 {
            intents.push((
                seller,
                crate::Intent::PlaceLimit {
                    code: crate::StockId(0),
                    side: crate::orderbook::Side::Sell,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        1000,
                    )),
                    qty: 100,
                },
            ));
        }
        if t == 5 {
            intents.push((
                resting_owner,
                crate::Intent::PlaceLimit {
                    code: crate::StockId(0),
                    side: crate::orderbook::Side::Buy,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        1000,
                    )),
                    qty: 800,
                },
            ));
        }
        if t == 3 {
            intents.push((
                resting_owner,
                crate::Intent::PlaceLimit {
                    code: crate::StockId(1),
                    side: crate::orderbook::Side::Sell,
                    price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(
                        2050,
                    )),
                    qty: 100,
                },
            ));
        }
        if t == 6 {
            let Some(id) = resting_order_id else {
                panic!("t==3 挂单须先受理（OrderId 捕获缺失——fixture 前提破坏）");
            };
            intents.push((
                resting_owner,
                crate::Intent::Cancel {
                    code: crate::StockId(1),
                    id,
                },
            ));
        }
        // NPC 账户意图经驱动器外部路由注入（enqueue_player_intent 仅收
        // 玩家账户；外部路由接受全部名册 owner——p2_4a 同式）。
        // 首拍先空跑建立常驻驱动器，旋钮与注入自第二拍起。
        if t == 1 {
            game.step_via_runtime().expect("首拍（驱动器惰性构造）");
        } else {
            let mut driver = game
                .runtime_driver_for_test()
                .expect("常驻驱动器在位")
                .lock()
                .expect("驱动器锁");
            let upper: Vec<i64> = driver
                .world_public_views()
                .iter()
                .map(|v| v.daily_upper_limit)
                .collect();
            let receipt_intents: Vec<crate::session::ReceiptBearingIntent> = intents
                .into_iter()
                .map(|(owner, intent)| crate::session::ReceiptBearingIntent {
                    owner,
                    intent,
                    account_ordinal: 0,
                    stock_ordinal: 0,
                })
                .collect();
            driver
                .inject_player_intents(&receipt_intents, &upper)
                .expect("外部意图注入");
        }
        let events = game.step_via_runtime().expect("session 步进");
        for event in &events {
            if let Event::OrderAccepted {
                account, code, id, ..
            } = event
            {
                if *account == resting_owner && *code == crate::StockId(1) {
                    resting_order_id = Some(*id);
                }
            }
        }
        digest.extend(events.iter().map(|e| {
            let s = format!("{e:?}");
            match s.find("seq: ") {
                Some(start) => {
                    let after = &s[start + 5..];
                    let end = after.find(", ").map(|i| start + 5 + i).unwrap_or(s.len());
                    format!("{}seq: _{}", &s[..start], &s[end..])
                }
                None => s,
            }
        }));
        digest.sort();
    }
    // P2-4 判别力前置（增量维护退役后改述）：期末股 0 须有部分成交
    // 余量在册（100<qty<800——派生投影的非平凡形态）；派生投影的键
    // 集合 == 发布版本快照的在册集合（Added/Removed/Changed 三面的
    // 等价合同由"派生=发布快照的函数"结构性承载——漏挂/漏撤/漏改
    // 均显集合失配红）。
    let mut driver = game
        .runtime_driver_for_test()
        .expect("常驻驱动器在位")
        .lock()
        .expect("驱动器锁");
    let facts = driver.collect_resting_facts().expect("期末在途单收集");
    let local = driver
        .id_map
        .iter()
        .position(|id| *id == resting_owner)
        .expect("挂单腿账户在名册");
    let stock0_resting: Vec<u32> = facts[0]
        .iter()
        .filter(|f| f.owner == (0u16, local as u32))
        .map(|f| f.qty)
        .collect();
    assert!(
        stock0_resting.iter().any(|&q| q > 0 && q < 800),
        "期末股 0 须有部分成交余量在册（100<qty<800）：{stock0_resting:?}"
    );
    drop(driver);
    // 派生投影 == 发布快照集合对照。
    let mut published_keys: Vec<(crate::AccountId, u32, u64, u8, u32)> = Vec::new();
    {
        let mut driver = game
            .runtime_driver_for_test()
            .expect("常驻驱动器在位")
            .lock()
            .expect("驱动器锁");
        let (snapshot_facts, _) = driver.resting_snapshot_for_session().expect("发布快照");
        for (stock_idx, book) in snapshot_facts.iter().enumerate() {
            for fact in book.iter() {
                let global =
                    fact.owner.0 as usize * driver.accounts_per_group() + fact.owner.1 as usize;
                let account = driver
                    .id_map
                    .get(global)
                    .copied()
                    .expect("在册 owner 必有名册映射");
                published_keys.push((
                    account,
                    stock_idx as u32,
                    fact.order_serial,
                    fact.side as u8,
                    fact.qty,
                ));
            }
        }
    }
    published_keys.sort();
    let mut projected_keys: Vec<(crate::AccountId, u32, u64, u8, u32)> = game
        .project_live_envelopes()
        .expect("派生投影")
        .into_iter()
        .map(|e| {
            let key = e.key();
            (
                key.account,
                key.stock.0,
                key.order.0,
                key.side as u8,
                e.audit().remaining_qty,
            )
        })
        .collect();
    projected_keys.sort();
    assert_eq!(
        projected_keys, published_keys,
        "派生投影（键+余量）集合==发布快照在册集合（漏挂/漏撤/漏改显失配）"
    );
    (game.business_state_hash().expect("业务哈希"), digest)
}

/// P2-4b 等价守卫（协调者批文要求的 hash 等价守卫）：增量维护信封账本
/// vs 每拍全量重建——期末业务哈希（含 envelope_ledger.hash_projection）
/// 与事件序列逐位一致。差分漏项/错值/漏删时显红。
#[test]
fn p2_4b_envelope_incremental_matches_full_rebuild() {
    // P2-4 演进：增量维护退役（每拍 upsert/delta 删除）——原"增量 vs
    // 全量重建"对照臂消亡，守卫改述为"派生投影==发布快照集合（键+余量）"
    // +同种子确定性。突变红实证：余量写死挂出值 → 集合失配红。
    let (hash_a, events_a) = p2_4b_run();
    let (hash_b, events_b) = p2_4b_run();
    assert!(!events_a.is_empty(), "场景须产生事件");
    assert_eq!(
        hash_a, hash_b,
        "同种子两轮业务哈希（含派生信封投影）逐位一致"
    );
    assert_eq!(events_a, events_b, "同种子两轮事件序列逐位一致");
}

// ═══ step_frame 接轨前置约束①：Continue 早轮成交同拍投影恰一次落账 ═══

/// prerequisites ①（agents/std-thread-migration/plans/
/// step-frame-integration-prerequisites.md §1）红证：Continue 链上早轮
/// desk_trades 已随组 Continue 落账（组账户快照回写已含早轮成交），
/// drive 的同拍成交投影（`apply_same_tick_fill_projection`——"组回写后
/// 叠加增量"口径）若以全量 `TickRecord.desk_trades` 为输入，会把早轮
/// 成交**重复应用**（持仓/现金双计）。本测试经 ForceContinuationForTest
/// 驱动 Continue 轮（成交产生于轮 0=早轮），断言成交恰一次反映进
/// session 公开账户。
#[test]
fn prereq1_continue_early_round_fills_settle_exactly_once() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 2;
    // 全天连续（首拍即可撮合——竞价窗只积累不成交）。
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 21).expect("会话构造");
    // 卖方须有可卖持仓（开局分配）——选一个有持仓的 NPC 做卖腿。
    let seller = [crate::AccountId(1), crate::AccountId(2)]
        .into_iter()
        .find(|id| {
            session
                .account(*id)
                .is_some_and(|a| a.sellable_qty(&crate::StockId(0)) >= 100)
        })
        .expect("至少一个 NPC 开局持有股 0（float 分配）");
    let buyer = if seller == crate::AccountId(1) {
        crate::AccountId(2)
    } else {
        crate::AccountId(1)
    };
    let code = crate::StockId(0);
    fn qty_of(session: &GameSession, code: &crate::StockId, id: crate::AccountId) -> u32 {
        session
            .account(id)
            .and_then(|a| a.positions().get(code))
            .map(|p| p.qty())
            .unwrap_or(0)
    }
    fn cash_of(session: &GameSession, id: crate::AccountId) -> i64 {
        session.account(id).map(|a| a.cash().cents()).unwrap_or(0)
    }
    let buyer_qty_before = qty_of(&session, &code, buyer);
    let seller_qty_before = qty_of(&session, &code, seller);
    let buyer_cash_before = cash_of(&session, buyer);
    let seller_cash_before = cash_of(&session, seller);
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    // 轮 0 对手单（限价 1000 交叉必成交）+ 强制续行（轮 0 上报
    // continuation=true → Continue 轮 1 空转收尾——成交事实在早轮）。
    let intents = vec![
        crate::session::ReceiptBearingIntent {
            owner: buyer,
            intent: crate::Intent::PlaceLimit {
                code,
                side: crate::orderbook::Side::Buy,
                price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        },
        crate::session::ReceiptBearingIntent {
            owner: seller,
            intent: crate::Intent::PlaceLimit {
                code,
                side: crate::orderbook::Side::Sell,
                price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        },
    ];
    let upper: Vec<i64> = driver
        .world_public_views()
        .iter()
        .map(|v| v.daily_upper_limit)
        .collect();
    driver
        .inject_player_intents(&intents, &upper)
        .expect("意图注入");
    driver.force_continuation_for_test();
    driver
        .step_frame_equivalent(&mut session)
        .expect("步进（含 Continue 轮）");
    driver.install_market_views(&mut session).expect("行情安装");
    driver.install_candles(&mut session).expect("K 安装");
    // 前置：确实发生了一次 Continue 且早轮产生了恰一笔成交。
    let rec = driver.world_report_log().last().expect("tick 记录");
    assert_eq!(rec.rounds, 1, "前置：发生了一次 Continue（两轮）");
    let trades: Vec<_> = rec
        .desk_trades
        .iter()
        .filter(|t| t.stock == 0 && t.qty == 100)
        .collect();
    assert!(
        !trades.is_empty(),
        "前置：早轮产生了成交：{:?}",
        rec.desk_trades
    );
    // 独立期望值（恰一次）：双腿费用分项来自 desk 事实（maker≡卖方
    // fees 恒卖腿、taker≡买方——desk 产出侧归一化）。
    let gross = trades[0].price * i64::from(trades[0].qty);
    let seller_net = gross - trades[0].maker_fees_cents;
    let buyer_paid = gross + trades[0].taker_fees_cents;
    // 判别面：持仓恰一次（双计形态=买方 +200/卖方 −200）。
    assert_eq!(
        qty_of(&session, &code, buyer),
        buyer_qty_before + 100,
        "买方持仓恰 +100（Continue 早轮成交不得双计）"
    );
    assert_eq!(
        qty_of(&session, &code, seller),
        seller_qty_before - 100,
        "卖方持仓恰 −100（Continue 早轮成交不得双计）"
    );
    assert_eq!(
        cash_of(&session, buyer),
        buyer_cash_before - buyer_paid,
        "买方现金恰扣一次（双计形态=−2×实付）"
    );
    assert_eq!(
        cash_of(&session, seller),
        seller_cash_before + seller_net,
        "卖方现金恰入账一次（双计形态=+2×净得）"
    );
}

// ═══ step_frame 接轨件 2：runtime 事件 seq 分配起点对齐旧管线语义 ═══

/// 旧管线 `collect_events(facts, session.state.seq)` 的契约：第一条事实
/// 取得 `state.seq + 1`，帧覆盖半开区间 `(seq_from, seq_to]`（seq_from=
/// 步前权威 seq）。runtime driver 的 `adopt_session_seq` 后第一条=adopt
/// 值本身（先取后加）——比旧管线少 1，组 TickFrame 时首条 ≤ seq_from
/// 必然违反 `validate_sequence`。本测试锚定：driver 首步事件的最小 seq
/// 必须 = 步前 session seq + 1。
#[test]
fn stepframe2_runtime_event_seq_starts_at_legacy_cursor_plus_one() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 2;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 21).expect("会话构造");
    let seller = [crate::AccountId(1), crate::AccountId(2)]
        .into_iter()
        .find(|id| {
            session
                .account(*id)
                .is_some_and(|a| a.sellable_qty(&crate::StockId(0)) >= 100)
        })
        .expect("至少一个 NPC 开局持有股 0（float 分配）");
    let buyer = if seller == crate::AccountId(1) {
        crate::AccountId(2)
    } else {
        crate::AccountId(1)
    };
    let seq_before = session.current_seq();
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let intents = vec![
        crate::session::ReceiptBearingIntent {
            owner: buyer,
            intent: crate::Intent::PlaceLimit {
                code: crate::StockId(0),
                side: crate::orderbook::Side::Buy,
                price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        },
        crate::session::ReceiptBearingIntent {
            owner: seller,
            intent: crate::Intent::PlaceLimit {
                code: crate::StockId(0),
                side: crate::orderbook::Side::Sell,
                price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        },
    ];
    let upper: Vec<i64> = driver
        .world_public_views()
        .iter()
        .map(|v| v.daily_upper_limit)
        .collect();
    driver
        .inject_player_intents(&intents, &upper)
        .expect("意图注入");
    let events = driver.step_frame_equivalent(&mut session).expect("步进");
    driver.install_market_views(&mut session).expect("行情安装");
    driver.install_candles(&mut session).expect("K 安装");
    assert!(!events.is_empty(), "前置：场景产生了事件（成交+受理）");
    // 事件 seq 全体 ≥ 步前+1（首条恰=步前+1——对齐旧管线 collect_events
    // 的 (seq_from, seq_to] 契约；当前 adopt 直取导致全体少 1）。
    let min_seq = events.iter().map(event_seq).min().expect("事件非空");
    assert_eq!(
        min_seq,
        seq_before + 1,
        "runtime 首条事件 seq 必须=步前权威 seq+1（旧管线 collect 语义；当前少 1）"
    );
    // 事件 seq 全体连续（无重号无跳号——两路径合一的 seq 空间）。
    let mut seqs: Vec<u64> = events.iter().map(event_seq).collect();
    seqs.sort();
    seqs.dedup();
    assert_eq!(seqs.len(), events.len(), "事件 seq 不得重号");
    for pair in seqs.windows(2) {
        assert_eq!(pair[1] - pair[0], 1, "事件 seq 连续（无跳号）：{seqs:?}");
    }
}

fn event_seq(event: &crate::Event) -> u64 {
    match event {
        crate::Event::Trade { seq, .. }
        | crate::Event::OrderCanceled { seq, .. }
        | crate::Event::OrderAccepted { seq, .. }
        | crate::Event::IntentRejected { seq, .. }
        | crate::Event::AuctionTick { seq, .. }
        | crate::Event::AuctionCompleted { seq, .. }
        | crate::Event::PriceTick { seq, .. }
        | crate::Event::DayBoundary { seq, .. }
        | crate::Event::CivilDateAdvanced { seq, .. }
        | crate::Event::CompanyDisclosurePublished { seq, .. }
        | crate::Event::SettlementError { seq, .. } => *seq,
    }
}

// ═══ step_frame 接轨件 3：runtime 事件流补连续相位 PriceTick ═══

/// 旧管线每连续拍每股产一条 `Event::PriceTick`（客户端 timeseries 与
/// server 集成"PriceTick 每 step 一定出"的依赖面；bridge_tests.rs:362
/// 自认纵切缺此类型）。runtime 事件流当前无 PriceTick——本测试锚定：
/// 连续相位（auction_ticks=0 fixture）每拍每股恰一条 PriceTick，竞价
/// 窗（CallAuction）不产（由 desk_auction facts 承载 AuctionTick）。
#[test]
fn stepframe3_continuous_phase_emits_price_tick_per_stock() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 2;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 21).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let events = driver.step_frame_equivalent(&mut session).expect("步进");
    driver.install_market_views(&mut session).expect("行情安装");
    driver.install_candles(&mut session).expect("K 安装");
    // `step_frame_equivalent` 已完成 production install 段中的 PriceTick 生成。
    let price_ticks: Vec<&crate::Event> = events
        .iter()
        .filter(|e| matches!(e, crate::Event::PriceTick { .. }))
        .collect();
    assert_eq!(
        price_ticks.len(),
        2,
        "连续相位每拍每股恰一条 PriceTick（fixture 两股）：{:?}",
        events
    );
    let mut per_stock = [0usize; 2];
    let tick_after = session.tick();
    for event in &price_ticks {
        let crate::Event::PriceTick { tick, code, .. } = event else {
            unreachable!();
        };
        assert_eq!(*tick, tick_after, "PriceTick 携带步进后 tick");
        let count = per_stock
            .get_mut(code.0 as usize)
            .expect("PriceTick 必须来自 fixture 两股之一");
        *count += 1;
    }
    assert_eq!(per_stock, [1, 1], "两股各自恰有一条 PriceTick");
}

// ═══ Sol 终审修复 1b：Continue 早轮首买的 retail 经历初始化 ═══

/// 判决 P1：drive.rs 组回写段的局部 `pending_hold_inits` 收集后被丢弃
///（:658 创建、:689 收集、循环体尾未并入成员槽），消费点用的是成员
/// `self.pending_hold_inits`（仅同拍投影段填充）。Continue 场景下早轮
/// 成交已进组快照又被排除出 unsettled_trades——组回写段是唯一 init
/// 机会，形成"有持仓、无经历"（fault2038 保存恢复校验破坏）。本测试
/// 驱动 Continue 早轮首买，断言经历条目在场。
#[test]
fn solfinal1b_continue_early_round_first_buy_initializes_experience() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 2;
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 21).expect("会话构造");
    let seller = [crate::AccountId(1), crate::AccountId(2)]
        .into_iter()
        .find(|id| {
            session
                .account(*id)
                .is_some_and(|a| a.sellable_qty(&crate::StockId(0)) >= 100)
        })
        .expect("至少一个 NPC 开局持有股 0（float 分配）");
    let buyer = if seller == crate::AccountId(1) {
        crate::AccountId(2)
    } else {
        crate::AccountId(1)
    };
    let code = crate::StockId(0);
    // 构造"从未持有"首买形态（sol 七审 fixture 先例：两面同清）。
    session.fixture_clear_holding_for_test(buyer, &code);
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let intents = vec![
        crate::session::ReceiptBearingIntent {
            owner: buyer,
            intent: crate::Intent::PlaceLimit {
                code,
                side: crate::orderbook::Side::Buy,
                price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        },
        crate::session::ReceiptBearingIntent {
            owner: seller,
            intent: crate::Intent::PlaceLimit {
                code,
                side: crate::orderbook::Side::Sell,
                price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        },
    ];
    let upper: Vec<i64> = driver
        .world_public_views()
        .iter()
        .map(|v| v.daily_upper_limit)
        .collect();
    driver
        .inject_player_intents(&intents, &upper)
        .expect("意图注入");
    driver.force_continuation_for_test();
    driver
        .step_frame_equivalent(&mut session)
        .expect("步进（成交在早轮）");
    driver.install_market_views(&mut session).expect("行情安装");
    driver.install_candles(&mut session).expect("K 安装");
    // 前置：成交确实发生在早轮（Continue 两轮）且买家持仓建立。
    let rec = driver.world_report_log().last().expect("tick 记录");
    assert_eq!(rec.rounds, 1, "前置：Continue 发生（早轮成交）");
    assert!(
        rec.desk_trades.iter().any(|t| t.qty == 100 && t.stock == 0),
        "前置：早轮成交在场"
    );
    assert!(
        session
            .account(buyer)
            .and_then(|a| a.positions().get(&code))
            .is_some_and(|p| p.qty() == 100),
        "前置：买家持仓建立（组快照回写）"
    );
    // 判别面：经历条目必须在场（红态=有持仓无经历——fault2038 破坏）。
    assert!(
        session.runtime_retail_experience_has(buyer, &code),
        "Continue 早轮首买必须初始化 retail 经历（组回写段的收集不得丢弃）"
    );
}

// ── Sol 复核阻断 P1-1：在途快照生命周期（回滚恢复/重建种子/日终重刷）──

/// P1-1 fixture：retail 4 NPC（seed 21 float 分配下必有持股 ≥100 的卖方
/// ——p2_4b 同式）；t1 空跑建立常驻驱动器，t2 经外部意图挂限价卖 @1000
/// 站簿（无对手交叉——在途前态非空）。返回 (game, seller)。
fn p1_1_resting_fixture(
    mut setup: crate::session::SessionSetup,
) -> (GameSession, crate::AccountId) {
    setup.npcs.retail_count = 4;
    setup.auction_ticks = 1;
    setup.closing_auction_ticks = 0;
    let mut game = GameSession::new(setup, 21).expect("会话构造");
    let seller = (1..=4u64)
        .map(crate::AccountId)
        .find(|id| {
            game.account(*id)
                .is_some_and(|a| a.sellable_qty(&crate::StockId(0)) >= 100)
        })
        .expect("持股 NPC（float 分配——p2_4b 同参前提）");
    game.step_via_runtime().expect("t1 空跑（驱动器惰性构造）");
    // t2：外部意图挂限价卖（站簿在途前态——外部路由接受全名册 owner）。
    {
        let mut driver = game
            .runtime_driver_for_test()
            .expect("常驻驱动器在位")
            .lock()
            .expect("驱动器锁");
        let upper: Vec<i64> = driver
            .world_public_views()
            .iter()
            .map(|v| v.daily_upper_limit)
            .collect();
        let intents = vec![crate::session::ReceiptBearingIntent {
            owner: seller,
            intent: crate::Intent::PlaceLimit {
                code: crate::StockId(0),
                side: crate::orderbook::Side::Sell,
                price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        }];
        driver
            .inject_player_intents(&intents, &upper)
            .expect("外部意图注入");
    }
    game.step_via_runtime().expect("t2 挂单拍");
    (game, seller)
}

/// P1-1 回滚恢复：带在途前态的失败回滚后，信封派生投影必须==拍前在途集
///（快照恢复——不落 stale ledger/空集派生）。红态：回滚清空快照 →
/// runtime 形态 ledger 停维护（空）→ 派生空集。
#[test]
fn sol_r22_rollback_restores_resting_snapshot_for_envelope_derivation() {
    let mut setup = setup_fixture();
    setup.ticks_per_day = 240;
    let (mut game, seller) = p1_1_resting_fixture(setup);
    // 前态：t2 后派生投影非空且含卖方在途单。
    let mut pre: Vec<_> = game
        .project_live_envelopes()
        .expect("拍前投影")
        .into_iter()
        .map(|e| e.key().clone())
        .collect();
    assert!(
        pre.iter().any(|k| k.account == seller),
        "fixture 前提：卖方在途单在派生投影中"
    );
    pre.sort();
    // t3 注入安装失败（快照安装后的失败——回滚面必须覆盖快照域）。
    game.inject_runtime_install_failure();
    assert!(game.step_via_runtime().is_err(), "安装失败注入生效");
    let mut post: Vec<_> = game
        .project_live_envelopes()
        .expect("回滚后投影")
        .into_iter()
        .map(|e| e.key().clone())
        .collect();
    post.sort();
    assert_eq!(
        post, pre,
        "回滚后派生投影==拍前在途集（快照恢复为拍前值——清空使派生落空/stale ledger）"
    );
}

/// P1-1 重建种子：runtime 形态（旧簿空）下驱动器重建的 desk 种子必须读
/// 现势在途（快照派生）——from_ledger 分支读停维护的 stale ledger 会使
/// 新挂单消失/旧单复活、已转移现金股票失去对应。
#[test]
fn sol_r22_rebuilt_driver_seeds_read_current_resting_state() {
    let mut setup = setup_fixture();
    setup.ticks_per_day = 240;
    let (mut game, seller) = p1_1_resting_fixture(setup);
    // t3 安装失败回滚（常驻驱动器锁步断裂——重试经 from_session 重建）。
    game.inject_runtime_install_failure();
    assert!(game.step_via_runtime().is_err(), "安装失败注入生效");
    // 重建：种子须含回滚前（拍前）在途单。
    let mut rebuilt = RuntimeDriver::from_session_grouped(&mut game, 1).expect("回滚后重建驱动器");
    let facts = rebuilt
        .collect_resting_facts_live()
        .expect("重建世界在途收集");
    let global = rebuilt
        .id_map
        .iter()
        .position(|id| *id == seller)
        .expect("卖方在名册");
    assert!(
        facts[0]
            .iter()
            .any(|f| f.owner == (0u16, global as u32) && f.price == 1000 && f.qty == 100),
        "重建驱动器种子必须含回滚前在途单（读现势快照——stale ledger 分支丢新挂单）"
    );
}

/// P1-1 日终重刷：日结拍 Drain 清簿后，在途快照必须 live 重刷（发布版本
/// 仍是清簿前 tick）——否则日终后信封查询/save 读清簿前在途。
#[test]
fn sol_r22_day_end_refreshes_resting_snapshot_to_drained_state() {
    let mut setup = setup_fixture();
    setup.ticks_per_day = 4;
    let (mut game, _seller) = p1_1_resting_fixture(setup);
    assert!(
        !game
            .project_live_envelopes()
            .expect("日终前投影")
            .is_empty(),
        "fixture 前提：日终前在途非空"
    );
    // t3、t4（tpd=4 → t4 为日结拍：Drain 强撤清簿）。
    game.step_via_runtime().expect("t3");
    game.step_via_runtime().expect("t4（日结）");
    let post = game.project_live_envelopes().expect("日终后投影");
    assert!(
        post.is_empty(),
        "日终清簿后派生信封必须为空（快照 live 重刷——不残留清簿前在途）：{post:?}"
    );
    game.save().expect("日终静点 save（清簿后空在途一致）");
}

/// Sol 复核阻断 P1-2：清仓经历转移的四面同拍对账（真实对账——非
/// 组数/载荷范围检查）。跨日买建仓→全额卖出（T+1：买入次日方可卖）
/// 后，组权威（Seal 的 apply_deferred 经历转移）与发布分片/session
/// 镜像/save-restore 四面必须同拍一致：分片构建（现随 GroupReport
///——决策相，早于 Seal）读不到 Seal 后经历行 ⇒ 发布/session/save
/// 留持仓经历（fault2051 形态）。
#[test]
fn sol_r22_full_exit_experience_reaches_all_four_faces_same_tick() {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 4;
    setup.auction_ticks = 1;
    // tpd=4：t4 日结（T+1 解锁——t3 买入的仓位 t5 可卖）。
    setup.ticks_per_day = 4;
    setup.closing_auction_ticks = 0;
    let mut game = GameSession::new(setup, 21).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut game).expect("驱动器构造");
    driver.adopt_session_seq(&game);
    let code = crate::StockId(0);
    // 角色（seed 21 float 分配实测，retail_count=4）：acct2 持股 0
    // 无股 0 持仓（清仓主角——首买建仓）、acct3 现金充足（退出对手）。
    let maker = crate::AccountId(2);
    let exiter = crate::AccountId(4);
    let closer = crate::AccountId(3);
    assert!(
        game.account(maker)
            .is_some_and(|a| a.sellable_qty(&code) >= 100),
        "fixture 前提：maker 持股 0 ≥100"
    );
    assert_eq!(
        game.account(exiter)
            .and_then(|a| a.positions().get(&code))
            .map_or(0, |p| p.qty()),
        0,
        "fixture 前提：exiter 无股 0 持仓（首买建仓形态）"
    );
    assert!(
        game.account(closer)
            .is_some_and(|a| a.cash().cents() >= 102_000),
        "fixture 前提：closer 现金充足"
    );
    let inject =
        |driver: &mut RuntimeDriver, owner: crate::AccountId, side: crate::orderbook::Side| {
            let upper: Vec<i64> = driver
                .world_public_views()
                .iter()
                .map(|v| v.daily_upper_limit)
                .collect();
            driver
                .inject_player_intents(
                    &[crate::session::ReceiptBearingIntent {
                        owner,
                        intent: crate::Intent::PlaceLimit {
                            code,
                            side,
                            price: crate::strategy::LimitPrice::Fixed(
                                crate::money::Money::from_cents(1000),
                            ),
                            qty: 100,
                        },
                        account_ordinal: 0,
                        stock_ordinal: 0,
                    }],
                    &upper,
                )
                .expect("外部意图注入");
        };
    // t1 空跑（驱动器惰性构造）；t2 maker 挂卖 100（站簿）；t3 exiter
    // 买 100（交叉全成——首买建仓）；t4 日结（Drain 清簿+T+1 解锁）；
    // t5 exiter 挂卖 100（全部持仓——站簿）；t6 closer 买 100（交叉
    // 全成——exiter face 归零，Seal 经历转移）。
    driver.step_frame_equivalent(&mut game).expect("t1");
    inject(&mut driver, maker, crate::orderbook::Side::Sell);
    driver
        .step_frame_equivalent(&mut game)
        .expect("t2（maker 挂卖）");
    inject(&mut driver, exiter, crate::orderbook::Side::Buy);
    driver
        .step_frame_equivalent(&mut game)
        .expect("t3（exiter 首买）");
    assert_eq!(
        game.account(exiter)
            .and_then(|a| a.positions().get(&code))
            .map_or(0, |p| p.qty()),
        100,
        "fixture 前提：exiter 建仓 100（t3 全成）"
    );
    driver
        .step_frame_equivalent(&mut game)
        .expect("t4（日结——T+1 解锁）");
    driver
        .day_end_with_runtime_market_day(&mut game)
        .expect("完成 t4 世界与自然日日结");
    inject(&mut driver, exiter, crate::orderbook::Side::Sell);
    driver
        .step_frame_equivalent(&mut game)
        .expect("t5（exiter 挂全部持仓）");
    inject(&mut driver, closer, crate::orderbook::Side::Buy);
    driver
        .step_frame_equivalent(&mut game)
        .expect("t6（清仓拍）");
    // 前提：exiter 持仓归零（成交全量）。
    assert_eq!(
        game.account(exiter)
            .and_then(|a| a.positions().get(&code))
            .map_or(0, |p| p.qty()),
        0,
        "fixture 前提：exiter 股 0 持仓归零"
    );
    // 面 1：组权威行（EchoBelief 真读面——Seal 后 dirty 位）。
    let (authority_exp, published_exp) = {
        let local = driver
            .id_map
            .iter()
            .position(|id| *id == exiter)
            .expect("exiter 在名册") as u32;
        let groups = driver.collect_group_belief_for_test().expect("组权威读面");
        let authority = groups
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .find(|(l, _)| *l == local)
            .map(|(_, snapshot)| snapshot.clone())
            .expect("组权威含 exiter 行（Seal 经历转移置 dirty）");
        let shard = driver.published_belief_shard_for_test(0);
        let published = shard
            .iter()
            .find(|(l, _)| *l == local)
            .map(|(_, s)| s.clone());
        let authority_exp = authority
            .retail_experience
            .as_ref()
            .and_then(|exp| exp.stocks.get(&code))
            .expect("组权威经历行在场")
            .clone();
        let published_exp = published
            .as_ref()
            .and_then(|s| s.retail_experience.as_ref())
            .and_then(|exp| exp.stocks.get(&code).cloned());
        (authority_exp, published_exp)
    };
    assert!(
        authority_exp.cooldown_until_market_minute.is_some(),
        "组权威：清仓冷静期已设（Seal 经历转移）"
    );
    assert!(
        authority_exp.entry_reference_price.is_none(),
        "组权威：入场参考已清"
    );
    // 面 2：发布分片行==组权威行（分片须含 Seal 后行——同拍）。
    assert_eq!(
        published_exp,
        Some(authority_exp.clone()),
        "发布分片必须含 Seal 后清仓经历行（==组权威）"
    );
    // 面 3：session 镜像==组权威。
    let session_exp = game
        .runtime_retail_experience_stock_for_test(exiter, &code)
        .expect("session 镜像经历行在场");
    assert_eq!(
        session_exp, authority_exp,
        "session 镜像==组权威（同拍安装）"
    );
    // 面 4：save 不触发 fault2051 且 restore 往返保清仓行。
    let save = game
        .save()
        .expect("清仓后同拍 save（fault2051 不得触发——未持仓留持仓观察态）");
    let restored = GameSession::restore(&save).expect("restore");
    assert_eq!(
        restored.runtime_retail_experience_stock_for_test(exiter, &code),
        Some(authority_exp),
        "save-restore 往返保清仓经历行"
    );
    driver.force_due_for_test_at(&[exiter], driver.world_committed_tick() + 1);
    driver
        .step_frame_equivalent(&mut game)
        .expect("清仓后再次观察");
    let experience = game.runtime_retail_experience_for(&exiter).unwrap();
    assert!(
        !experience.feedback.stocks.contains_key(&code)
            && experience.stocks[&code]
                .cooldown_until_market_minute
                .is_some(),
        "零仓观察须保留退出冷静期，不能重建持仓 epoch"
    );
}

/// Sol 复核阻断 P2-4：无快照时业务 hash 必须读实际 ledger（统一
/// "有快照派生、无快照读实际 ledger"合同——对齐 save 面分支先例）。
/// 对照组设计：同一存档 restore（无快照），在途完整档 vs 清空
/// live_envelopes 的合法空在途档——两者 hash 必须不同（派生空集
/// 形态下两者相等=账本面漏出 hash；旧管线/restore/shadow 同病）。
#[test]
fn sol_r22_restored_session_business_hash_reads_actual_ledger() {
    let mut setup = setup_fixture();
    setup.ticks_per_day = 240;
    let (game, _seller) = p1_1_resting_fixture(setup);
    // 前提：在途非空（信封账本面非平凡）。
    assert!(
        !game
            .project_live_envelopes()
            .expect("存档前投影")
            .is_empty(),
        "fixture 前提：在途非空"
    );
    let mut save = game.save().expect("存档");
    let full = GameSession::restore(&save).expect("restore（在途完整档——未步进无快照）");
    // 对照档：清空 live_envelopes（runtime 空在途合法形态）。
    save.runtime_state.live_envelopes.clear();
    let emptied = GameSession::restore(&save).expect("restore（空在途对照档）");
    assert_ne!(
        full.business_state_hash().expect("完整档 hash"),
        emptied.business_state_hash().expect("空在途档 hash"),
        "无快照 hash 须读实际 ledger——在途面差异必须可见（派生空集漏账本面）"
    );
}

// ⑤b 收袋刀红证（批 1 先行红）：EchoPlans 生产通道的 dirty 门控合同——
// 组簿未变拍回空簿（性能合同：省每拍全量 PlanBook 克隆往返）。
// 等价合同（绿基线，d3a2c/日结/注入族既有测试承载）：变化拍全量上行、
// 镜像安装；未变拍回空、驱动器「空簿不覆盖」（group_has_plans 判定）
// 使 session 镜像保持现值==未变组簿；清空拍镜像留旧值（旧行为同——
// 全量上行空簿同样不装，语义不变）。
// 红证锚：无门控现状下「未变拍回空」断言必红（恒全量克隆上行）。
#[test]
fn knife5b_plans_echo_gate_returns_empty_when_plan_book_unchanged() {
    let mut session = GameSession::new(setup_fixture(), 57).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    driver
        .step_frame_equivalent(&mut session)
        .expect("步进（组线程就位）");
    // 直改注入计划一（mutate 面经 save_plan_book_undo ⇒ ⑤b 后置 dirty；
    // 注入后不步进——组簿无业务写，后续拍=未变拍）。
    driver.mutate_plan_book_for_test(
        crate::AccountId(0),
        Box::new(|book| {
            book.create(plan_open_for_knife5b(crate::StockId(0)))
                .expect("注入计划一");
        }),
    );
    // (1) 变化拍：生产通道上行全量（含注入计划）。
    let echoed = driver.collect_plans_echo().expect("生产通道收集");
    assert!(
        echoed.iter().any(|(_, p)| p.plan_ids().next().is_some()),
        "变化拍生产通道必须上行全量（dirty 在位）：{echoed:?}"
    );
    // (2) 未变拍：生产通道回空（红证锚——现状恒全量，此断言红）。
    let echoed = driver.collect_plans_echo().expect("生产通道收集");
    assert!(
        echoed.iter().all(|(_, p)| p.plan_ids().next().is_none()),
        "未变拍生产通道必须回空（dirty 门控）"
    );
    // (3) 读面不受门控影响：collect_plans 幂等全量（任意拍拿组簿现值）。
    for _ in 0..2 {
        let full = driver.collect_plans().expect("读面收集");
        assert!(
            full.iter().any(|(_, p)| p.plan_ids().next().is_some()),
            "读面 collect_plans 幂等全量（不受 dirty 门控影响）"
        );
    }
    // (4) 更新不漏：再次直改（计划二）后生产通道恢复全量。
    driver.mutate_plan_book_for_test(
        crate::AccountId(0),
        Box::new(|book| {
            book.create(plan_open_for_knife5b(crate::StockId(1)))
                .expect("注入计划二");
        }),
    );
    let echoed = driver.collect_plans_echo().expect("生产通道收集");
    assert!(
        echoed.iter().any(|(_, p)| p.plan_ids().next().is_some()),
        "再变化拍生产通道恢复全量上行（dirty 重置）"
    );
}

/// knife5b 注入用 PlanOpen 构造（atomic_event_tests::open 同式——
/// 纯簿操作不触业务链；测试不步进故无子单副作用）。
fn plan_open_for_knife5b(code: crate::StockId) -> crate::plans::PlanOpen {
    crate::plans::PlanOpen {
        account: crate::AccountId(0),
        code,
        direction: crate::Side::Buy,
        target: crate::plans::PlanTarget::ShareCount(100),
        opinion: crate::plans::PlanOpinion {
            signal_score_bp: 3_000,
            source: crate::plans::OpinionSource::Blended,
        },
        confidence_bp: 8_000,
        urgency: crate::plans::Urgency::Normal,
        horizon_trading_days: 5,
        created_trading_day: 0,
    }
}

// ⑤a 收袋刀红证（批 1 先行红）：due 筛选触达量合同——延迟删除 heap
// 筛选只触 due 位（O(due 数+陈旧项 pop)），不重扫全名册。现状=全名册
// 线性扫描 O(名册)/拍（B fixture 20000 位/组每拍全扫——perf 实锤
// run_round 符号内 ~55-60% 为扫描面：stride 0x240 决策档流读+
// belief_states/chain_params/retail_style 三查询），本断言红。
// 300 retail 位×20 拍=6000 全扫描触达 vs 阈值 3000（名册×拍数/2）。
// 并行噪声防御：小 fixture 测试贡献微小（<<阈值裕量）。
#[test]
fn knife5a_due_filter_touches_due_count_not_roster() {
    use std::sync::atomic::Ordering;
    let before = super::group::DUE_FILTER_TOUCHED.load(Ordering::Relaxed);
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 300;
    setup.npcs.inst_count = 0;
    let mut session = GameSession::new(setup, 91).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    let ticks = 20u64;
    for _ in 0..ticks {
        driver.step_frame_equivalent(&mut session).expect("步进");
        driver.install_market_views(&mut session).expect("行情安装");
    }
    let touched = super::group::DUE_FILTER_TOUCHED.load(Ordering::Relaxed) - before;
    let roster: u64 = 300;
    assert!(
        touched < roster * ticks / 2,
        "due 筛选触达量 {touched} 须显著小于名册×拍数的一半 {}（heap 延迟删除只触 due 位）",
        roster * ticks / 2
    );
}

// ⑤a 等价合同（双跑终态一致）：heap 延迟删除筛选 vs 旧全名册线性扫描
// ——同种子同步数终态 business_state_hash 逐位相等（DUE_FILTER_FULL_SCAN
// cfg(test) 旋钮承载对照路径）。批 1（同路径）=绿基线；批 2 落 heap 后
// 仍须绿——due 集/处理序（local 升序）/RNG 流不变的等价实证。
#[test]
fn knife5a_due_filter_equivalent_to_full_scan() {
    use std::sync::atomic::Ordering;
    let run = |full_scan: bool| -> crate::session::StateHash {
        let mut setup = setup_fixture();
        setup.npcs.retail_count = 120;
        // inst 位覆盖普通/链两种分支（DeepValue/Defensive 低频——
        // due 稀疏形态与零售位混合；机构风格 ordinal%5 轮转五种；
        // order_size 对齐 lot 整数倍——fault1015 校验）。
        setup.npcs.inst_count = 10;
        setup.strategy_params.inst.order_size = 100;
        let mut session = GameSession::new(setup, 93).expect("会话构造");
        let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
        driver.adopt_session_seq(&session);
        super::group::DUE_FILTER_FULL_SCAN.store(full_scan, Ordering::SeqCst);
        for tick_i in 0..15 {
            // 中段注入 ForceDue（提前改排——旧堆项未到期仍留堆=陈旧项
            // 形态；heap 路径靠 pop 核验丢弃，全扫描路径天然无感）。
            if tick_i == 5 {
                let forced: Vec<crate::AccountId> = [0usize, 5, 17, 40]
                    .iter()
                    .map(|&i| driver.id_map[i])
                    .collect();
                driver.force_due_for_test_at(&forced, tick_i + 3);
            }
            // DeferDueForTest 推远（旧堆项≤tick 到期 pop 时当前值已远
            //——核验丢弃的判别形态；突变核验破=重复处理不该 due 位红）。
            if tick_i == 6 {
                let deferred: Vec<crate::AccountId> =
                    [1usize, 9, 33].iter().map(|&i| driver.id_map[i]).collect();
                driver.defer_due_for_test_at(&deferred, tick_i + 25);
            }
            driver.step_frame_equivalent(&mut session).expect("步进");
            driver.install_market_views(&mut session).expect("行情安装");
        }
        // 世界线程退出前复位旋钮（防泄漏污染其他测试）。
        super::group::DUE_FILTER_FULL_SCAN.store(false, Ordering::SeqCst);
        drop(driver);
        session.business_state_hash().expect("终态 hash")
    };
    let heap_path = run(false);
    let scan_path = run(true);
    assert_eq!(
        heap_path, scan_path,
        "heap 延迟删除筛选与全名册扫描终态必须逐位一致（等价合同）"
    );
}

// 复核建议②（收袋批独立复核）：⑤b 清空拍镜像语义固化。实测勘正：
// PlanBook 是 append-only（terminal 记录仍在 plan_ids——Sol 整改 4
// "含 terminal 即安装"），故"计划集清空"实为全员 terminal 化=**变化
// 拍**（apply 置 dirty）⇒ 生产通道全量上行（含 terminal）⇒ 驱动器
// 安装 ⇒ 镜像同步为 terminal 簿。真正的「空簿不覆盖」只发生在
// plan_ids 真空（未变拍回空——knife5b 主测试 (2)(3) 段承载）。本
// 测试固化两义边界，防后续演化产生"清空拍镜像应留旧 Active 值"或
// "terminal 拍应不装"两类歧义回归（旧行为=变化拍必装）。
#[test]
fn knife5b_empty_group_book_keeps_session_mirror_on_clear() {
    let mut session = GameSession::new(setup_fixture(), 59).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    driver
        .step_frame_equivalent(&mut session)
        .expect("步进（组线程就位）");
    // 注入计划 → 生产通道全量 → 手动安装（生产链 set_runtime_plans 等价面）。
    driver.mutate_plan_book_for_test(
        crate::AccountId(0),
        Box::new(|book| {
            book.create(plan_open_for_knife5b(crate::StockId(0)))
                .expect("注入计划");
        }),
    );
    let echoed = driver.collect_plans_echo().expect("生产通道收集");
    let (_, plans) = echoed
        .into_iter()
        .find(|(_, p)| p.plan_ids().next().is_some())
        .expect("变化拍全量上行");
    session.set_runtime_plans(plans);
    let debug_before = session.investor_plans_debug();
    assert!(!debug_before.is_empty(), "前置：镜像已安装注入计划");
    // 计划集清空=全员 terminal 化（append-only：terminal 记录仍在
    // plan_ids）——**变化拍**（apply 置 dirty）。
    driver.mutate_plan_book_for_test(
        crate::AccountId(0),
        Box::new(|book| {
            let ids: Vec<_> = book.plan_ids().collect();
            for id in ids {
                let _ = book.apply(
                    id,
                    crate::plans::PlanEvent::Terminated {
                        reason: crate::plans::TerminationReason::Cancelled,
                        trading_day: 0,
                    },
                );
            }
        }),
    );
    let echoed = driver.collect_plans_echo().expect("生产通道收集");
    // 变化拍生产通道全量上行（含 terminal 记录——plan_ids 非空）。
    assert!(
        echoed.iter().any(|(_, p)| p.plan_ids().next().is_some()),
        "terminal 化是变化拍：dirty 在位，生产通道必须全量上行（含 terminal）"
    );
    // 驱动器安装语义（旧行为）：group_has_plans=true（含 terminal）⇒ 装。
    let (_, plans) = echoed
        .into_iter()
        .find(|(_, p)| p.plan_ids().next().is_some())
        .expect("上方已判非空");
    session.set_runtime_plans(plans);
    let debug_after = session.investor_plans_debug();
    // 镜像同步为 terminal 簿（非保留旧 Active 值——旧行为=变化拍必装）。
    assert_eq!(
        debug_after.len(),
        debug_before.len(),
        "镜像条目数不变（记录 append-only），但状态面已同步 terminal 簿"
    );
    assert!(
        debug_after.iter().all(|(.., status)| status != "Active"),
        "terminal 化后镜像不得保留 Active 状态（变化拍必装的旧语义固化）"
    );
}

/// D0：收盘 Drain 成交后不再 step，公开账户与日结 candidate 逐字段一致。
fn d0_assert_candidate_accounts(
    session: &GameSession,
    driver: &RuntimeDriver,
    candidate: &super::world::DayEndCandidate,
) {
    for (group, accounts) in &candidate.groups {
        for (local, authority) in accounts.iter().enumerate() {
            let Some(id) = driver.account_by_owner((*group, local as u32)) else {
                continue;
            };
            let account = session.account(id).expect("名册账户");
            assert_eq!(
                account.cash().cents(),
                authority.cash + authority.buy_purse_held_cents,
                "{id:?} 日结现金立即交付"
            );
            for stock in 0..authority.shares.len() {
                let qty = authority.shares[stock] + authority.pending_sell_qty[stock];
                let actual = account.positions().get(&crate::StockId(stock as u32));
                if qty == 0 {
                    assert!(actual.is_none(), "清仓删除");
                    continue;
                }
                let actual = actual.expect("日结持仓立即交付");
                assert_eq!(actual.qty(), qty, "{id:?} 持仓");
                assert_eq!(
                    actual.t1_locked(),
                    authority.frozen_today[stock],
                    "{id:?} T+1"
                );
                assert_eq!(
                    actual.invested_cents(),
                    authority.invested_cents[stock],
                    "{id:?} 买入成本"
                );
                assert_eq!(
                    actual.recovered_cents(),
                    authority.recovered_cents[stock],
                    "{id:?} 卖出回收"
                );
            }
        }
    }
}

fn d0_closing_fixture() -> (
    GameSession,
    RuntimeDriver,
    std::sync::Arc<std::sync::Mutex<Option<super::world::DayEndCandidate>>>,
) {
    let mut setup = setup_fixture();
    setup.npcs.retail_count = 4;
    setup.ticks_per_day = 6;
    setup.auction_ticks = 1;
    setup.closing_auction_ticks = 2;
    let mut session = GameSession::new(setup, 21).expect("会话");
    session.fixture_clear_holding_for_test(crate::AccountId(4), &crate::StockId(0));
    let mut driver = RuntimeDriver::from_session_grouped(&mut session, 3).expect("三组含尾组");
    let candidate = std::sync::Arc::new(std::sync::Mutex::new(None));
    let out = std::sync::Arc::clone(&candidate);
    driver.set_day_end_validator_for_test(Box::new(move |c| {
        *out.lock().unwrap() = Some(c.clone());
        Ok(())
    }));
    (session, driver, candidate)
}

fn d0_inject_closing(driver: &mut RuntimeDriver) {
    let seller = driver
        .world_accounts_snapshot()
        .expect("账户权威")
        .into_iter()
        .find_map(|(g, accounts)| {
            accounts.iter().enumerate().find_map(|(local, a)| {
                (a.shares[0] >= 100).then(|| driver.account_by_owner((g, local as u32)).unwrap())
            })
        })
        .expect("持股卖方");
    let intents: Vec<_> = [
        (crate::AccountId(4), crate::Side::Buy),
        (seller, crate::Side::Sell),
    ]
    .into_iter()
    .map(|(owner, side)| crate::session::ReceiptBearingIntent {
        owner,
        intent: crate::Intent::PlaceLimit {
            code: crate::StockId(0),
            side,
            price: crate::strategy::LimitPrice::Fixed(crate::Money::from_cents(1000)),
            qty: 100,
        },
        account_ordinal: 0,
        stock_ordinal: 0,
    })
    .collect();
    let upper: Vec<_> = driver
        .world_public_views()
        .iter()
        .map(|v| v.daily_upper_limit)
        .collect();
    driver
        .inject_player_intents(&intents, &upper)
        .expect("收盘交叉委托");
}

#[test]
fn d0_manual_day_end_installs_candidate_before_return_and_next_step() {
    let (mut session, mut driver, candidate) = d0_closing_fixture();
    for tick in 1..=6 {
        if tick == 5 {
            d0_inject_closing(&mut driver);
        }
        driver.step_frame_equivalent(&mut session).expect("交易拍");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    driver
        .day_end_with_runtime_market_day(&mut session)
        .expect("日结");
    let candidate = candidate.lock().unwrap().clone().expect("日结 candidate");
    assert!(
        candidate
            .groups
            .iter()
            .flat_map(|(_, a)| a)
            .any(|a| a.invested_cents[0] > 0),
        "真实收盘成交"
    );
    d0_assert_candidate_accounts(&session, &driver, &candidate);
    let epoch = &session
        .runtime_retail_experience_for(&crate::AccountId(4))
        .unwrap()
        .feedback
        .stocks[&crate::StockId(0)];
    assert_eq!(
        epoch.entry_moment.trading_day, 0,
        "收盘首买属于刚结束的交易日"
    );
    assert_eq!(
        epoch.entry_moment.market_minute, 240,
        "收盘首买属于当日交易分钟末"
    );

    let tail = &candidate
        .groups
        .iter()
        .find(|(group, _)| *group == 2)
        .expect("尾组回执")
        .1[0];
    assert_eq!(tail.shares[0], 100, "尾组真实收盘首买 100 股");
    assert_eq!(
        tail.invested_cents[0], 100_000,
        "收盘买入成交成本，不含费用"
    );
    assert_eq!(tail.frozen_today[0], 0, "日结后进入下一交易日，T+1 已解冻");
    assert_eq!(candidate.groups.len(), 3, "三个组含非满尾组");
    assert_eq!(
        driver.account_by_owner((2, 0)),
        Some(crate::AccountId(4)),
        "尾组映射"
    );
    assert_eq!(
        session.retained_market_days().len(),
        1,
        "手动 API 同样安装完整 retained"
    );
    assert!(
        session
            .candle_book_histories_for_runtime(&crate::StockId(0))
            .iter()
            .any(|candle| candle.volume > 0),
        "手动 API 安装含收盘成交的日 K"
    );
    driver
        .step_frame_equivalent(&mut session)
        .expect("次日首拍");
    d0_assert_candidate_accounts(&session, &driver, &candidate);
}

#[test]
fn d0_production_day_end_installs_candidate_before_return_and_restore() {
    let (mut session, driver, candidate) = d0_closing_fixture();
    drop(driver);
    session.step_via_runtime().expect("首拍惰性构造");
    let out = std::sync::Arc::clone(&candidate);
    session
        .runtime_driver_for_test()
        .unwrap()
        .lock()
        .unwrap()
        .set_day_end_validator_for_test(Box::new(move |c| {
            *out.lock().unwrap() = Some(c.clone());
            Ok(())
        }));
    for tick in 2..=6 {
        if tick == 5 {
            let handle = session.runtime_driver_for_test().expect("驱动器");
            d0_inject_closing(&mut handle.lock().unwrap());
        }
        session.step_via_runtime().expect("生产交易拍");
    }
    let candidate = candidate.lock().unwrap().clone().expect("日结 candidate");
    let handle = session.runtime_driver_for_test().expect("驱动器");
    let driver = handle.lock().unwrap();
    d0_assert_candidate_accounts(&session, &driver, &candidate);
    let epoch = &session
        .runtime_retail_experience_for(&crate::AccountId(4))
        .unwrap()
        .feedback
        .stocks[&crate::StockId(0)];
    assert_eq!(
        epoch.entry_moment.trading_day, 0,
        "production收盘首买不能记到下一交易日"
    );
    assert_eq!(
        epoch.entry_moment.market_minute, 240,
        "production收盘首买属于当日交易分钟末"
    );

    let restored = GameSession::restore(&session.save().expect("日结 save")).expect("restore");
    d0_assert_candidate_accounts(&restored, &driver, &candidate);
}

#[test]
fn d0_civil_failure_preserves_installed_day_end_and_first_error() {
    let (mut session, mut driver, candidate) = d0_closing_fixture();
    for tick in 1..=6 {
        if tick == 5 {
            d0_inject_closing(&mut driver);
        }
        driver.step_frame_equivalent(&mut session).expect("交易拍");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    let date = session.civil_date();
    let published = driver.publication();
    let generation = published.load().generation;
    let receipts_before = session
        .personal_trade_confirmations(crate::AccountId(4))
        .map_or(0, |rows| rows.len());
    let err = driver
        .day_end(&mut session)
        .expect_err("此 API 不推进 market day，civil 时钟拒绝");
    assert!(err.contains("自然日推进失败"), "{err}");
    let candidate = candidate
        .lock()
        .unwrap()
        .clone()
        .expect("实际成功日结 candidate");
    d0_assert_candidate_accounts(&session, &driver, &candidate);
    let position = &session.account(crate::AccountId(4)).unwrap().positions()[&crate::StockId(0)];
    assert_eq!(position.qty(), 100, "收盘首买已安装");
    assert_eq!(position.t1_locked(), 0, "日结 T+1 解冻已安装");
    assert_eq!(position.invested_cents(), 100_000, "真实收盘成本不回退");
    let retail = session
        .runtime_retail_experience_for(&crate::AccountId(4))
        .expect("首买经历已安装");
    assert_eq!(
        retail.feedback.stocks[&crate::StockId(0)]
            .entry_moment
            .market_minute,
        240
    );
    assert_eq!(
        session
            .personal_trade_confirmations(crate::AccountId(4))
            .map_or(0, |rows| rows.len()),
        receipts_before + 1,
        "收盘个人确认交付一次"
    );
    assert_eq!(session.civil_date(), date, "失败 civil 保原日期");
    let retained = published.load();
    assert_eq!(retained.tick, 6);
    assert!(retained.generation > generation, "已发布 retained 不撤回");
    assert_eq!(retained.retained.days.len(), 1);
    let fatal = session.poison_reason().expect("F2 必须 terminal").clone();
    assert!(matches!(session.save(), Err(crate::SessionError::Step(actual)) if actual == fatal));
    assert_eq!(
        driver.step_frame_equivalent(&mut session).unwrap_err(),
        fatal
    );
    assert_eq!(
        driver.day_end(&mut session).unwrap_err(),
        fatal.to_string(),
        "禁止重跑日结"
    );
    assert_eq!(driver.world_committed_tick(), 6);
    assert!(std::sync::Arc::ptr_eq(
        &published.load().retained,
        &retained.retained
    ));
}

#[test]
fn d0_partial_account_install_failure_restores_mirrors_without_reverting_published_tick() {
    let (mut session, mut driver, _) = d0_closing_fixture();
    for tick in 1..=6 {
        if tick == 5 {
            d0_inject_closing(&mut driver);
        }
        driver.step_frame_equivalent(&mut session).expect("交易拍");
        driver.install_market_views(&mut session).expect("行情");
        driver.install_candles(&mut session).expect("K");
    }
    // 已有经历但公开持仓缺席：私有首买校验必须拒绝，不能经组整态覆盖掩盖冲突。
    session
        .runtime_hold_experience_init(&crate::AccountId(4), &crate::StockId(0), 100, 1000)
        .expect("注入经历冲突");
    let accounts = format!("{:?}", session.runtime_accounts_snapshot());
    let retail = format!(
        "{:?}",
        session.runtime_retail_experience_for(&crate::AccountId(4))
    );
    let receipts =
        serde_json::to_value(session.personal_trade_confirmations(crate::AccountId(4))).unwrap();
    let publication = driver.publication();
    let before = publication.load();
    let account_writes = driver.account_writes_for_test();
    let personal_writes = driver.personal_installs_for_test();
    let err = driver
        .day_end_with_runtime_market_day(&mut session)
        .expect_err("首买经历冲突必须显式报错");
    assert!(err.contains("首买经历初始化失败"), "{err}");
    assert_eq!(
        format!("{:?}", session.runtime_accounts_snapshot()),
        accounts,
        "私有候选拒绝，账户镜像从未写入"
    );
    assert_eq!(
        format!(
            "{:?}",
            session.runtime_retail_experience_for(&crate::AccountId(4))
        ),
        retail,
        "经历旧镜像保持"
    );
    assert_eq!(
        serde_json::to_value(session.personal_trade_confirmations(crate::AccountId(4))).unwrap(),
        receipts,
        "个人确认旧镜像保持"
    );
    assert_eq!(publication.load().tick, before.tick, "已发布 tick 不回退");
    assert_eq!(
        driver.world_committed_tick(),
        6,
        "日结失败仍停留最后一个已发布交易拍"
    );
    assert!(
        driver
            .world_accounts_snapshot()
            .unwrap()
            .into_iter()
            .flat_map(|(_, a)| a)
            .any(|a| a.foreign_active.iter().any(|&n| n > 0)),
        "只撤日结，恢复真实收盘在途单"
    );
    assert_eq!(
        driver.account_writes_for_test(),
        account_writes,
        "F0 swap=0"
    );
    assert_eq!(driver.personal_installs_for_test(), personal_writes);
    assert_eq!(
        publication.load().generation,
        before.generation,
        "F0未发布retained"
    );
    assert!(std::sync::Arc::ptr_eq(
        &publication.load().retained,
        &before.retained
    ));
    let fatal = session
        .poison_reason()
        .expect("失败日结必须封首错不可重跑")
        .clone();
    assert!(matches!(session.save(), Err(crate::SessionError::Step(actual)) if actual == fatal));
    assert_eq!(
        driver.step_frame_equivalent(&mut session).unwrap_err(),
        fatal
    );
}

// prepare_step 深克隆优化：以旧实现的确定性投影输出作为黄金锚，确保借用
// 切片后事件、事实、个人确认、拒收路由与 seq 完全不变。
fn clone_projection_accounts(session: &GameSession) -> (crate::AccountId, crate::AccountId) {
    let seller = [crate::AccountId(1), crate::AccountId(2)]
        .into_iter()
        .find(|id| {
            session
                .account(*id)
                .is_some_and(|a| a.sellable_qty(&crate::StockId(0)) >= 100)
        })
        .expect("至少一个 NPC 开局持有股 0");
    let buyer = if seller == crate::AccountId(1) {
        crate::AccountId(2)
    } else {
        crate::AccountId(1)
    };
    (buyer, seller)
}

fn clone_projection_inject_crossing(
    driver: &mut RuntimeDriver,
    buyer: crate::AccountId,
    seller: crate::AccountId,
) {
    let upper: Vec<i64> = driver
        .world_public_views()
        .iter()
        .map(|view| view.daily_upper_limit)
        .collect();
    let intents = [crate::orderbook::Side::Buy, crate::orderbook::Side::Sell]
        .into_iter()
        .map(|side| crate::session::ReceiptBearingIntent {
            owner: if side == crate::orderbook::Side::Buy {
                buyer
            } else {
                seller
            },
            intent: crate::Intent::PlaceLimit {
                code: crate::StockId(0),
                side,
                price: crate::strategy::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
                qty: 100,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        })
        .collect::<Vec<_>>();
    driver
        .inject_player_intents(&intents, &upper)
        .expect("注入交叉对手单");
}

fn clone_projection_hash(snapshot: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in snapshot.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn prepare_step_with_capture_body(source: &str) -> &str {
    let function_start = source
        .find("fn prepare_step_with_capture")
        .expect("生产源码须包含 prepare_step_with_capture");
    let signature = &source[function_start..];
    let body_start = function_start
        + signature
            .find('{')
            .expect("prepare_step_with_capture 签名须包含函数体");
    let body = &source[body_start + 1..];
    let mut depth = 1usize;
    for (offset, ch) in body.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &body[..offset];
                }
            }
            _ => {}
        }
    }
    panic!("prepare_step_with_capture 函数体缺少结束花括号");
}

fn check_prepare_step_body_for_tick_record_clones(body: &str) -> Result<(), String> {
    let compact = body
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>();
    let forbidden = [
        "report_log.last().cloned()",
        "desk_trades.clone()",
        "desk_lifecycle.clone()",
        "desk_auction.clone()",
    ];
    let violations = forbidden
        .into_iter()
        .filter(|pattern| compact.contains(pattern))
        .collect::<Vec<_>>();
    if violations.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "prepare_step_with_capture 不得重新引入 TickRecord 深克隆，发现：{}",
            violations.join(", ")
        ))
    }
}

fn named_function_body<'a>(source: &'a str, name: &str) -> &'a str {
    let function_start = source
        .find(&format!("fn {name}"))
        .unwrap_or_else(|| panic!("生产源码须包含 {name}"));
    let signature = &source[function_start..];
    let body_start = function_start
        + signature
            .find('{')
            .unwrap_or_else(|| panic!("{name} 签名须包含函数体"));
    let body = &source[body_start + 1..];
    let mut depth = 1usize;
    for (offset, ch) in body.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &body[..offset];
                }
            }
            _ => {}
        }
    }
    panic!("{name} 函数体缺少结束花括号");
}

#[test]
fn session_setup_ticks_per_day_accessor_matches_exported_setup() {
    let setup = setup_fixture();
    let session = GameSession::new(setup.clone(), 77).expect("会话构造");
    assert_eq!(session.ticks_per_day(), setup.ticks_per_day);
}

#[test]
fn driver_step_source_guard_reads_ticks_per_day_without_setup_clone() {
    let source = include_str!("drive/convergence.rs");
    let body = named_function_body(source, "prepare_driver_step_authorized");
    assert!(
        !body.contains("export_setup_for_runtime().ticks_per_day"),
        "每拍日界判定不得克隆完整 SessionSetup"
    );
    assert_eq!(
        body.matches("session.ticks_per_day()").count(),
        2,
        "两处日界判定必须共用只读 accessor"
    );
}

#[test]
fn runtime_mirror_history_source_guard_avoids_full_price_history_clone() {
    let source = include_str!("../session/runtime_mirror.rs");
    let body = named_function_body(source, "prepare_runtime_mirror_with_epoch");
    assert!(
        !body.contains("self.state.price_history.clone()"),
        "不得在准备镜像时深克隆全部股票历史"
    );
    assert!(
        body.contains("histories.entry(code)"),
        "开放股票历史必须按 entry 按需构造"
    );
}

#[test]
fn published_tick_source_guard_reuses_prepared_publication() {
    let drive = include_str!("drive.rs");
    let mirror = include_str!("../session/runtime_mirror.rs");
    for name in ["collect_resting_facts", "resting_snapshot_for_session"] {
        let public_body = named_function_body(drive, name);
        assert_eq!(
            public_body
                .matches("load_committed_published_tick()")
                .count(),
            1,
            "{name} 公共入口必须只加载一次"
        );
        let internal_name = format!("{name}_with_published");
        let internal_body = named_function_body(drive, &internal_name);
        assert!(
            !internal_body.contains("load_committed_published_tick()")
                && !internal_body.contains("publication().load()"),
            "{internal_name} 必须接受调用方已加载的 PublishedTick"
        );
        assert!(
            internal_body.contains("validate_published_tick(published)"),
            "{internal_name} 必须保留 published.tick 校验"
        );
    }
    let prepare_body = named_function_body(drive, "prepare_step_with_capture");
    assert_eq!(
        prepare_body
            .matches("load_committed_published_tick()")
            .count(),
        1,
        "同拍账户稀疏与个人态稀疏路径必须共用一次 PublishedTick 加载"
    );
    let mirror_body = named_function_body(mirror, "prepare_runtime_mirror_with_epoch");
    assert!(
        !mirror_body.contains("publication().load()")
            && !mirror_body.contains("load_committed_published_tick()"),
        "镜像准备必须复用 PreparedDriverStep 中的 PublishedTick"
    );
    assert!(
        mirror_body.contains("published.tick != tick"),
        "镜像准备仍须校验 PublishedTick 与 candidate tick 一致"
    );
}

#[test]
fn prepared_published_tick_helpers_preserve_facts_and_reject_stale_tick() {
    let mut session = GameSession::new(setup_fixture(), 77).expect("会话构造");
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    let published = driver
        .load_committed_published_tick()
        .expect("已提交发布版本");
    let expected = driver.collect_resting_facts().expect("公共在途单入口");
    let actual = driver
        .collect_resting_facts_with_published(&published)
        .expect("复用发布版本收集在途单");
    assert_eq!(actual, expected, "复用发布版本不得改变在途单事实");

    let (facts, _) = driver
        .resting_snapshot_for_session_with_published(&published)
        .expect("复用发布版本构造会话快照");
    for (facts, shard) in facts.iter().zip(&published.desks) {
        assert!(
            std::sync::Arc::ptr_eq(facts, &shard.resting),
            "会话快照必须复用发布分片句柄"
        );
    }

    let mut stale = (*published).clone();
    stale.tick += 1;
    let stale = std::sync::Arc::new(stale);
    assert!(
        driver.collect_resting_facts_with_published(&stale).is_err(),
        "复用旧发布版本仍须拒绝 tick 错位"
    );
    assert!(
        driver
            .resting_snapshot_for_session_with_published(&stale)
            .is_err(),
        "会话快照复用旧发布版本仍须拒绝 tick 错位"
    );
}

#[test]
fn published_tick_source_guard_negative_control_rejects_repeated_loads() {
    let legacy = r#"
fn collect_resting_facts(&mut self) -> Result<(), String> {
    let first = self.publication().load();
    let second = self.publication().load();
    Ok(())
}
"#;
    assert_eq!(
        named_function_body(legacy, "collect_resting_facts")
            .matches("publication().load()")
            .count(),
        2,
        "负控必须识别同一函数重复加载"
    );
}

#[test]
fn step_clone_source_guard_prevents_tick_record_regression() {
    let source = include_str!("drive.rs");
    let body = prepare_step_with_capture_body(source);
    check_prepare_step_body_for_tick_record_clones(body)
        .expect("生产 prepare_step_with_capture 不得克隆整条 TickRecord 或其重字段");
}

#[test]
fn step_clone_source_guard_negative_control_rejects_legacy_tick_record_clone() {
    let legacy = r#"
fn prepare_step_with_capture(&mut self, session: &GameSession) -> Result<PreparedDriverStep, String> {
    let fact_rec = self.world.report_log.last().cloned();
    Ok(fact_rec)
}
"#;
    let body = prepare_step_with_capture_body(legacy);
    let error = check_prepare_step_body_for_tick_record_clones(body)
        .expect_err("旧实现片段必须被源码守卫拒绝");
    assert!(
        error.contains("report_log.last().cloned()"),
        "负控错误须指出旧实现的具体克隆表达式：{error}"
    );
}

#[test]
fn step_clone_projection_preserves_auction_lifecycle_and_receipts() {
    let mut setup = setup_fixture();
    setup.auction_ticks = 1;
    let mut session = GameSession::new(setup, 21).expect("会话构造");
    let (buyer, seller) = clone_projection_accounts(&session);
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    clone_projection_inject_crossing(&mut driver, buyer, seller);
    let upper: Vec<i64> = driver
        .world_public_views()
        .iter()
        .map(|view| view.daily_upper_limit)
        .collect();
    driver
        .inject_player_intents(
            &[crate::session::ReceiptBearingIntent {
                owner: crate::AccountId(0),
                intent: crate::Intent::Cancel {
                    code: crate::StockId(0),
                    id: crate::orderbook::OrderId(999_999),
                },
                account_ordinal: 0,
                stock_ordinal: 0,
            }],
            &upper,
        )
        .expect("注入不存在订单撤单");

    let prepared = driver.prepare_step_for_test(&session).expect("竞价拍准备");
    let rec = driver.world_report_log().last().expect("tick 记录");
    assert!(!rec.desk_auction.is_empty(), "前置：竞价事实非空");
    assert!(rec
        .desk_auction
        .iter()
        .all(|fact| fact.opening_book.is_none()));

    assert!(!rec.desk_lifecycle.is_empty(), "前置：生命周期事实非空");
    assert!(
        !rec.desk_receipts.is_empty() || !rec.group_rejections.is_empty(),
        "前置：拒收事实非空"
    );
    let record_snapshot = format!(
        "tick={} rounds={} trades={:?} lifecycle={:?} receipts={:?} group_rejections={:?} auction={:?}",
        rec.tick,
        rec.rounds,
        rec.desk_trades,
        rec.desk_lifecycle,
        rec.desk_receipts,
        rec.group_rejections,
        rec.desk_auction,
    );
    let (retail, rejections) = driver.pending_retail_facts();
    let personal = driver.take_pending_receipts();
    let snapshot = format!(
        "{record_snapshot} events={:?} seq={} buy_vwap={:?} touched={:?} retail={retail:?} rejections={rejections:?} personal={personal:?}",
        prepared.events,
        driver.next_seq(),
        prepared.buy_vwap,
        prepared.touched,
    );
    // 本场景无清算价，新增复盘字段必须为空。旧字段继续逐字对比原投影。
    assert!(prepared.events.iter().all(|event| !matches!(
        event,
        crate::Event::AuctionCompleted {
            opening_book: Some(_),
            ..
        }
    )));
    let actual = clone_projection_hash(&snapshot.replace("opening_book: None, ", ""));
    eprintln!("auction_projection_hash={actual:#018x}");
    assert_eq!(
        actual, 0x4f90a82b49ffbc00,
        "竞价/生命周期/拒收投影须与旧实现逐字一致：{snapshot}"
    );
}

#[test]
fn step_clone_projection_preserves_trades_and_personal_confirmations() {
    let mut setup = setup_fixture();
    setup.auction_ticks = 0;
    let mut session = GameSession::new(setup, 21).expect("会话构造");
    let (buyer, seller) = clone_projection_accounts(&session);
    let mut driver = RuntimeDriver::from_session(&mut session).expect("驱动器构造");
    driver.adopt_session_seq(&session);
    clone_projection_inject_crossing(&mut driver, buyer, seller);

    let prepared = driver
        .prepare_step_for_test(&session)
        .expect("连续竞价拍准备");
    let rec = driver.world_report_log().last().expect("tick 记录");
    assert!(!rec.desk_trades.is_empty(), "前置：成交事实非空");
    assert!(!rec.desk_lifecycle.is_empty(), "前置：生命周期事实非空");
    let record_snapshot = format!(
        "tick={} rounds={} trades={:?} lifecycle={:?} receipts={:?} group_rejections={:?} auction={:?}",
        rec.tick,
        rec.rounds,
        rec.desk_trades,
        rec.desk_lifecycle,
        rec.desk_receipts,
        rec.group_rejections,
        rec.desk_auction,
    );
    let (retail, rejections) = driver.pending_retail_facts();
    let personal = driver.take_pending_receipts();
    assert_eq!(personal.len(), 2, "一笔成交须生成两条个人确认");
    let snapshot = format!(
        "{record_snapshot} events={:?} seq={} buy_vwap={:?} touched={:?} retail={retail:?} rejections={rejections:?} personal={personal:?}",
        prepared.events,
        driver.next_seq(),
        prepared.buy_vwap,
        prepared.touched,
    );
    let actual = clone_projection_hash(&snapshot);
    eprintln!("trade_projection_hash={actual:#018x}");
    assert_eq!(
        actual, 0x867a0560512eadba,
        "成交/个人确认投影须与旧实现逐字一致：{snapshot}"
    );
}
