use super::*;
use crate::{HotParams, InstParams, RetailParams};

pub(super) fn quote_setup(auction_ticks: u64) -> SessionSetup {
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
            code: StockCode("600888".to_owned()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1_000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 10_000_000,
            float_shares: 0,
        }],
        npcs: NpcSetup {
            retail_count: 0,
            inst_count: 1,
            hot_count: 0,
            retail_cash_median: Money::from_cents(10_000_000),
        },
        config: GameConfig::proposed_defaults(),
        strategy_params: StrategyParams {
            retail: RetailParams {
                arrival_rate: 0.0,
                order_size_mean: 100,
                chase_prob: 0.0,
            },
            inst: InstParams {
                margin: 0.05,
                order_size: 100,
            },
            hot: HotParams {
                lookback: 2,
                trend_threshold: 0.01,
                order_size: 100,
            },
        },
        ticks_per_day: if auction_ticks == 0 { 100 } else { 15_300 },
        auction_ticks,
        closing_auction_ticks: 0,
        history_len: 10,
        t1_enabled: true,
        float_allocation: FloatAllocation::random(),
        // 本 helper 要求首拍即可交易，开局必须使用开市日。
        start_date: crate::CivilDate::from_iso("2030-01-02").unwrap(),
        simulation_policy_id: SIMULATION_POLICY_ID.to_string(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    }
}

#[test]
fn restore_reconciles_edited_institution_holdings_without_fake_buys() {
    let session = GameSession::new(quote_setup(0), 42).unwrap();
    let mut save = session.save().unwrap();
    let account_id = *save.belief_books.keys().next().unwrap();
    let code = StockId(0);
    save.snapshot
        .accounts
        .get_mut(&account_id)
        .unwrap()
        .positions
        .insert(
            code,
            PositionSnap {
                qty: 100,
                t1_locked: 0,
                invested_cents: 100_000,
                recovered_cents: 0,
            },
        );

    let restored = GameSession::restore(&save).unwrap();
    let experience = restored.state.belief_participants[&account_id]
        .belief()
        .experience();
    assert_eq!(
        experience.feedback.stocks[&code].institutional_fees_paid,
        Some(Money::ZERO)
    );
    assert_eq!(experience.stocks[&code].last_buy_order_id, None);
    assert_eq!(experience.stocks[&code].last_buy_price, None);

    let mut edited_save = restored.save().unwrap();
    edited_save.next_order_id = 2;
    edited_save
        .snapshot
        .accounts
        .get_mut(&account_id)
        .unwrap()
        .positions
        .remove(&code);
    let book = edited_save.belief_books.get_mut(&account_id).unwrap();
    let experience = book.experience_mut();
    experience.stocks.get_mut(&code).unwrap().last_buy_price = Some(Money::from_cents(1_000));
    experience.stocks.get_mut(&code).unwrap().last_buy_order_id = Some(1);
    experience
        .stocks
        .get_mut(&code)
        .unwrap()
        .adverse_move_recorded = true;
    let reconciled = GameSession::restore(&edited_save).unwrap();
    let experience = reconciled.state.belief_participants[&account_id]
        .belief()
        .experience();
    assert!(!experience.feedback.stocks.contains_key(&code));
    assert_eq!(experience.stocks[&code].last_buy_price, None);
    assert_eq!(experience.stocks[&code].last_buy_order_id, None);
    assert_eq!(experience.stocks[&code].entry_reference_price, None);
    assert_eq!(experience.stocks[&code].peak_price_since_entry, None);
    assert!(!experience.stocks[&code].adverse_move_recorded);
}

#[test]
fn opening_institution_experience_is_unchanged_by_save_restore() {
    let mut setup = quote_setup(0);
    setup.stocks[0].float_shares = 100;
    let session = GameSession::new(setup, 42).unwrap();
    assert!(session
        .state
        .belief_participants
        .values()
        .map(|participant| participant.belief())
        .any(|book| !book.experience().feedback.stocks.is_empty()));
    let opening_experiences: BTreeMap<_, _> = session
        .state
        .belief_participants
        .iter()
        .map(|(id, participant)| (id, participant.belief()))
        .map(|(id, book)| (*id, book.experience().clone()))
        .collect();
    let restored = GameSession::restore(&session.save().unwrap()).unwrap();
    for (id, opening) in opening_experiences {
        assert_eq!(
            restored.state.belief_participants[&id]
                .belief()
                .experience(),
            &opening
        );
    }
}

// 下列断言的 fault 产生于 persistence 分片（码段 2000-2199）。码值已按
// persistence.rs 实际站点注释核对回填（S2 预测值 2132/2133/2134 整体偏移 +1）。
const FAULT_FUTURE_EXPERIENCE_CLOCKS: u16 = 2131;
const FAULT_INVALID_FAILURE_EXPERIENCE: u16 = 2132;
const FAULT_INVALID_TRADE_EXPERIENCE: u16 = 2133;

#[test]
fn saved_institution_feedback_rejects_future_clocks_and_invalid_failure_references() {
    let session = GameSession::new(quote_setup(0), 42).unwrap();
    let save = session.save().unwrap();
    let account_id = *save.belief_books.keys().next().unwrap();
    let code = StockId(0);
    let current = crate::experience::ExperienceMoment {
        civil_date: save.civil_clock.current_date,
        market_minute: 0,
        trading_day: 0,
    };

    let mut invalid_reference = save.clone();
    let feedback = &mut invalid_reference
        .belief_books
        .get_mut(&account_id)
        .unwrap()
        .experience_mut()
        .feedback;
    feedback.latest_moment = Some(current);
    feedback
        .failure_events
        .push(crate::experience::FailureEventRecord {
            code: StockId(9),
            order_id: Some(0),
            moment: current,
        });
    assert!(matches!(
        persistence::validate_save_slot(&invalid_reference),
        // 数值断言替代原文本断言 "invalid failure experience"。
        Err(SessionError::InvalidSave(fault)) if fault.code == FAULT_INVALID_FAILURE_EXPERIENCE
    ));

    let mut future = save;
    let future_moment = crate::experience::ExperienceMoment {
        market_minute: 1,
        ..current
    };
    let feedback = &mut future
        .belief_books
        .get_mut(&account_id)
        .unwrap()
        .experience_mut()
        .feedback;
    feedback.latest_moment = Some(future_moment);
    feedback
        .failure_events
        .push(crate::experience::FailureEventRecord {
            code,
            order_id: None,
            moment: future_moment,
        });
    assert!(matches!(
        persistence::validate_save_slot(&future),
        // 数值断言替代原文本断言 "future experience clocks" || "invalid failure experience"
        // （首错序由哪个码先出现验证）。
        Err(SessionError::InvalidSave(fault)) if fault.code == FAULT_FUTURE_EXPERIENCE_CLOCKS
            || fault.code == FAULT_INVALID_FAILURE_EXPERIENCE
    ));
}

#[test]
fn saved_institution_failure_requires_a_real_buy_identity() {
    let session = GameSession::new(quote_setup(0), 42).unwrap();
    let mut save = session.save().unwrap();
    let account = *save.belief_books.keys().next().unwrap();
    let moment = crate::experience::ExperienceMoment {
        civil_date: save.civil_clock.current_date,
        market_minute: 0,
        trading_day: 0,
    };
    let feedback = &mut save
        .belief_books
        .get_mut(&account)
        .unwrap()
        .experience_mut()
        .feedback;
    feedback.latest_moment = Some(moment);
    feedback
        .failure_events
        .push(crate::experience::FailureEventRecord {
            code: StockId(0),
            order_id: None,
            moment,
        });
    assert!(matches!(GameSession::restore(&save),
        // 数值断言替代原文本断言 "invalid failure experience"。
        Err(SessionError::InvalidSave(fault)) if fault.code == FAULT_INVALID_FAILURE_EXPERIENCE));
}

#[test]
fn saved_institution_buy_memory_requires_paired_identity() {
    let session = GameSession::new(quote_setup(0), 42).unwrap();
    let save = session.save().unwrap();
    let account = *save.belief_books.keys().next().unwrap();
    for (price, order, adverse) in [
        (Some(Money::from_cents(1000)), None, false),
        (None, Some(1), false),
        (None, None, true),
    ] {
        let mut invalid = save.clone();
        invalid.next_order_id = 2;
        invalid
            .belief_books
            .get_mut(&account)
            .unwrap()
            .experience_mut()
            .stocks
            .insert(
                StockId(0),
                crate::experience::RetailStockExperience {
                    last_buy_price: price,
                    last_buy_order_id: order,
                    adverse_move_recorded: adverse,
                    ..Default::default()
                },
            );
        assert!(
            matches!(GameSession::restore(&invalid),
            // 数值断言替代原文本断言 "invalid trade experience"。
            Err(SessionError::InvalidSave(fault)) if fault.code == FAULT_INVALID_TRADE_EXPERIENCE),
            "unpaired buy memory {price:?}/{order:?} or unsupported adverse flag must be rejected"
        );
    }
}

pub(super) fn retail_quote_setup() -> SessionSetup {
    let mut setup = quote_setup(0);
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 0;
    setup
}

fn buy(code: &StockId, price: i64) -> Intent {
    Intent::PlaceLimit {
        code: *code,
        side: Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(price)),
        qty: 100,
    }
}

pub(super) fn two_stock_quote_setup() -> SessionSetup {
    let mut setup = quote_setup(0);
    let second = StockCode("600889".to_owned());
    let mut spec = setup.stocks[0].clone();
    spec.code = second;
    setup.stocks.push(spec);
    setup
}

pub(super) fn force_attention_candidate(
    session: &mut GameSession,
    account: AccountId,
    tick: u64,
) {
    // Sol 整改注入通道（cfg(test) 分流）：runtime 驱动器在位时调度
    // 权威在组（P1-10）——显式 ForceDue 指令（组验证执行；不偷改
    // session 镜像）。旧管线（无驱动器）路径不变。Sol 二审修复集 5：
    // 首步前（驱动器不在位）走旧镜像路径——构造器自会话 attention
    // 恢复 next_due（镜像值即组权威起点）。
    #[cfg(test)]
    if session.runtime_driver.is_some() {
        let target = tick.max(session.state.tick + 1);
        session.force_due_via_runtime(&[account], target);
        return;
    }
    let attention = session.state.npc_attention.get_mut(&account).unwrap();
    attention.base_probability = 1.0;
    attention.next_attention_candidate_tick = tick;
    session.state.attention_scheduler.enqueue(tick, account);
}

// Sol 二审修复集 5 红证：首步前 seed 的 resting order 经构造期迁移
// 进入 runtime World，后继真实买单应能与它撮合；首步只出现受理事件
// 不足以证明旧挂单已经成为 World 的撮合输入。
// 此前首构造不迁入旧挂单：seed 只写 session 旧簿，runtime 世界不可见。
// 仅 runtime 模式有意义（native 缺省启用 runtime；`SMG_VERIFY_LEGACY_STEP=1`
// 回旧管线时 seed 本就在旧簿生效）。
#[cfg(all(test, libos_native))]
#[test]
fn sol5_seed_before_first_step_reaches_runtime_world() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut setup = retail_quote_setup();
    setup.stocks[0].float_shares = 1_000;
    setup.float_allocation = FloatAllocation::class_percentages(
        1.0,
        0.0,
        0.0,
        WithinKindDistribution::EqualPercentage,
    );
    let mut session = GameSession::new(setup, 311).unwrap();
    let code = StockId(0);
    let mut events = Vec::new();
    session.seed_order_for_test(
        AccountId(1),
        Intent::PlaceLimit {
            code,
            side: Side::Sell,
            price: LimitPrice::Fixed(Money::from_cents(900)),
            qty: 100,
        },
        &mut events,
    );
    session
        .construct_runtime_driver_lazy_for_test()
        .expect("构造期将真实 seed 挂单移交给 runtime World");
    let source_tick_before_live_read = session.tick();
    let seed_events_before_live_read = events.clone();
    let seeded_order = {
        let cell = session.runtime_driver_for_test().unwrap();
        let mut driver = cell.lock().unwrap();
        driver
            .collect_resting_facts_live()
            .expect("从 runtime World 交易部实时读点读取在途单")
            .into_iter()
            .flatten()
            .find(|fact| {
                fact.side == Side::Sell
                    && fact.price == 900
                    && fact.qty == 100
                    && driver.account_by_owner(fact.owner) == Some(AccountId(1))
            })
            .expect("首步前 seed 已是 runtime World 的真实 resting order")
    };
    assert_eq!(
        session.tick(),
        source_tick_before_live_read,
        "live 查询不推进 source tick"
    );
    assert_eq!(
        events, seed_events_before_live_read,
        "live 查询不发出 Start 或交易事件"
    );
    session
        .enqueue_player_intent(AccountId(0), buy(&code, 900))
        .expect("玩家买单登记");
    let step_events = session.step().expect("healthy step");
    assert!(
        step_events.iter().any(|event| matches!(
            event,
            Event::Trade {
                maker: AccountId(1),
                taker: AccountId(0),
                qty: 100,
                price,
                ..
            } if price.cents() == seeded_order.price
        )),
        "真实 seed resting order 必须参与撮合并产生两方 Trade"
    );
    let remaining = {
        let cell = session.runtime_driver_for_test().unwrap();
        let mut driver = cell.lock().unwrap();
        driver
            .collect_resting_facts()
            .expect("成交后读取 runtime 在途单")
    };
    assert!(
        remaining.iter().flatten().all(|fact| {
            !(fact.owner == seeded_order.owner
                && fact.side == seeded_order.side
                && fact.order_serial == seeded_order.order_serial)
        }),
        "全部成交后原 seed resting order 从 runtime World 在途簿移除"
    );
}

// Sol 三审修复 3：terminal 投影覆盖旧 Active 镜像——小型确定性
// fixture（组簿 terminal 记录经 set_runtime_plans 交付点覆盖 session
// 侧残留的旧 Active 镜像；不依赖巨量成交——全额成交即 Completed）。
#[test]
fn sol4th_terminal_projection_overwrites_stale_active_mirror() {
    let mut session = GameSession::new(quote_setup(0), 71).unwrap();
    let account = AccountId(1);
    let code = StockId(0);
    // session 侧残留旧 Active 镜像（迁移期注入面保护语义的对照起点）。
    session
        .state
        .plans
        .create(crate::plans::PlanOpen {
            account,
            code,
            direction: Side::Buy,
            target: crate::plans::PlanTarget::ShareCount(100),
            opinion: crate::plans::PlanOpinion {
                signal_score_bp: 3_000,
                source: crate::plans::OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: crate::plans::Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .expect("旧镜像计划创建");
    assert!(
        session
            .investor_plans_debug()
            .iter()
            .any(|(.., status)| status == "Active"),
        "前置：session 侧旧 Active 镜像在册"
    );
    // 组簿权威：同键计划的 terminal 记录（全额成交 ⇒ Completed）。
    let mut book = crate::plans::PlanBook::default();
    let pid = book
        .create(crate::plans::PlanOpen {
            account,
            code,
            direction: Side::Buy,
            target: crate::plans::PlanTarget::ShareCount(100),
            opinion: crate::plans::PlanOpinion {
                signal_score_bp: 3_000,
                source: crate::plans::OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: crate::plans::Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .expect("组簿计划创建");
    book.install_execution(pid, 100, Money::from_cents(1_000), 240)
        .expect("执行腿登记");
    book.record_child_submitted(account, &code, Side::Buy, crate::OrderId(7), 100, 0)
        .expect("子单身份登记");
    book.record_child_fill(account, &code, Side::Buy, crate::OrderId(7), 100, 0)
        .expect("全额成交推进");
    assert!(
        matches!(
            book.plan(pid).unwrap().status(),
            crate::plans::PlanStatus::Completed
        ),
        "前置：组簿记录为 terminal（Completed）"
    );
    session.set_runtime_plans(book);
    let debug = session.investor_plans_debug();
    assert!(
        debug.iter().any(|(.., status)| status == "Completed"),
        "terminal 记录经交付点投影可见：{debug:?}"
    );
    assert!(
        debug.iter().all(|(.., status)| status != "Active"),
        "旧 Active 镜像不残留（最后计划结束后被 terminal 覆盖）：{debug:?}"
    );
}

// Sol 五审修复 1/2 红证：同拍完整结算——step() 返回时本拍成交的
// 持仓/T+1/现金/成本已在公开 session 面（ADR-0017；此前买腿持仓/现金
// 迟一拍）。**不许多跑一拍让断言通过**（Sol 点名）——全部断言在本拍
// 返回值上；随后仅验证下一拍不双计、失败拍不泄漏。
#[test]
fn sol6th_same_tick_settlement_full_projection() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    use crate::orderbook::Side;
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 1;
    let mut session = GameSession::new(setup, 71).unwrap();
    let seller = AccountId(1);
    let buyer = AccountId(0);
    let code = StockId(0);
    let price = session.state.markets[&code].last_price();
    session
        .fixture_account_mut(&seller)
        .unwrap()
        .grant_position(code, 100, price)
        .unwrap();
    // fixture 人工分配的底仓同样需要开局持仓经历，没有历史佣金或买入单。
    session.reconcile_institutional_holdings().unwrap();
    session.seed_order_for_test(
        seller,
        Intent::PlaceLimit {
            code,
            side: Side::Sell,
            price: LimitPrice::Fixed(price),
            qty: 100,
        },
        &mut Vec::new(),
    );
    let seller_cash = session.state.accounts[&seller].cash();
    let buyer_cash = session.state.accounts[&buyer].cash();
    let gross = price.mul_shares(100).unwrap();
    let config = &session.state.setup.config;
    let seller_net = gross
        .sub(config.commission(gross).unwrap())
        .unwrap()
        .sub(config.stamp_tax(gross).unwrap())
        .unwrap()
        .sub(config.transfer_fee(gross).unwrap())
        .unwrap();
    let buyer_total =
        crate::session::buy_order_reservation(config, price, 100, Money::ZERO).unwrap();
    session
        .enqueue_player_intent(
            buyer,
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(price),
                qty: 100,
            },
        )
        .unwrap();
    let events = session.step().expect("healthy step");
    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::Trade {
                maker: AccountId(1),
                taker: AccountId(0),
                qty: 100,
                ..
            }
        )),
        "fixture 前提：本拍成交发生"
    );
    // 同拍全面断言（本拍返回值——不补拍）。
    let buyer_pos = session.state.accounts[&buyer].positions();
    assert_eq!(buyer_pos[&code].qty(), 100, "同拍：买方持仓入账");
    assert_eq!(
        buyer_pos[&code].t1_locked(),
        100,
        "同拍：T+1 冻结入账（买入当日不可卖）"
    );
    assert_eq!(
        session.state.accounts[&buyer].sellable_qty(&code),
        0,
        "同拍：可卖量=0（T+1）"
    );
    assert_eq!(
        buyer_pos[&code].invested_cents(),
        gross.cents(),
        "同拍：买方成本基（成交额）"
    );
    assert_eq!(
        session.state.accounts[&buyer].cash(),
        buyer_cash.sub(buyer_total).unwrap(),
        "同拍：买方现金扣全额预留（限价=成交价，全额成交）"
    );
    assert!(
        !session.state.accounts[&seller]
            .positions()
            .contains_key(&code),
        "同拍：卖方清仓条目删除"
    );
    assert_eq!(
        session.state.accounts[&seller].cash(),
        seller_cash.add(seller_net).unwrap(),
        "同拍：卖方现金净得入账"
    );
    let memory = session.state.belief_participants[&seller].belief().experience();
    assert!(!memory.feedback.stocks.contains_key(&code));
    assert_eq!(memory.feedback.exit_records.len(), 1);
    assert!(!memory.feedback.exit_records[0].realized_profit, "平价卖出扣费后不盈利");
    // 下一拍不双计（整值回写对齐——值保持）。
    session.step().expect("下一拍（无成交）");
    assert_eq!(
        session.state.accounts[&buyer].positions()[&code].qty(),
        100,
        "下一拍不双计：持仓保持"
    );
    assert_eq!(
        session.state.accounts[&buyer].cash(),
        buyer_cash.sub(buyer_total).unwrap(),
        "下一拍不双计：现金保持"
    );
    // Abort 不泄漏部分见 drive_tests::sol6th_same_tick_abort_leaks_nothing
    // （驱动器直连持有——世界校验器注入口在驱动器面）。
}

#[test]
fn accepted_retail_observation_persists_an_unheld_watchlist_stock() {
    let code = StockId(0);
    let retail = AccountId(1);
    let mut session = GameSession::new(retail_quote_setup(), 124).unwrap();
    force_attention_candidate(&mut session, retail, 0);

    session.step().expect("healthy step");

    let experience = &session.state.retail_experience[&retail];
    let stock = experience
        .stocks
        .get(&code)
        .expect("accepted observation must persist the reviewed unheld stock");
    assert_eq!(stock.entry_reference_price, None);
    assert_eq!(stock.last_buy_price, None);
    // T3（ADR-0042 §9.3/§9.7，A4 失败 2 双契约登记）：观察分钟一律 stamp
    // f(epoch)——本观察在 epoch 0 受理（D(0) 于消费 tick 入口生产同 tick
    // 消费），写入=day0 的 epoch-0 分钟（0）；step 返回后的
    // current_market_minute() 已推进到 f(1)，不再与观察 stamp 同拍。禁止
    // 加一/减 tick 修绿——按同一决策 epoch 的冻结观察基精确比较（v3）。
    assert_eq!(stock.last_observed_market_minute, 0);
    assert_ne!(
        stock.last_observed_market_minute,
        session.current_market_minute(),
        "发布节奏差：观察 stamp 停留在决策 epoch 的冻结分钟"
    );
}

#[test]
fn market_view_keeps_tick_samples_separate_from_completed_market_minutes() {
    let code = StockId(0);
    let mut session = GameSession::new(quote_setup(0), 1_001).unwrap();
    session.state.price_history.insert(
        code,
        [Money::from_cents(1_000), Money::from_cents(1_050)]
            .into_iter()
            .collect(),
    );
    session.state.market_minute_closes.insert(
        code,
        vec![
            MarketMinuteClose {
                absolute_trading_minute: 0,
                close: Money::from_cents(1_000),
            },
            MarketMinuteClose {
                absolute_trading_minute: 1,
                close: Money::from_cents(1_000),
            },
        ],
    );

    let view = session.build_market_view();
    assert_eq!(
        view.stocks[&code].recent_prices,
        vec![Money::from_cents(1_000), Money::from_cents(1_050)]
    );
    assert_eq!(
        view.stocks[&code].recent_market_minute_prices,
        vec![Money::from_cents(1_000), Money::from_cents(1_000)]
    );
}

#[test]
fn behavior_observation_remains_bounded_after_six_thousand_completed_days() {
    let code = StockId(0);
    let mut session = GameSession::new(quote_setup(0), 120).unwrap();
    let template = session.state.candle_book.histories()[&code][0].clone();
    session.state.candle_book.replace_history(
        code,
        (0..6_000)
            .map(|day| DailyCandle {
                time: i64::from(day) * 86_400,
                close: Money::from_cents(1_000 + i64::from(day % 100)),
                ..template.clone()
            })
            .collect::<Vec<_>>()
            .into(),
    );
    session.state.market_minute_closes.insert(
        code,
        vec![MarketMinuteClose {
            absolute_trading_minute: 0,
            close: Money::from_cents(1_100),
        }],
    );

    let retained =
        retained_behavior_daily_closes_history(&session.state.candle_book.histories()[&code]);
    assert_eq!(retained.len(), 250);
    assert_eq!(retained.first().unwrap().trading_day, 5_750);
    assert_eq!(retained.last().unwrap().trading_day, 5_999);

    let short = retained_behavior_daily_closes(
        &session.state.candle_book.histories()[&code]
            .iter()
            .take(100)
            .cloned()
            .collect::<Vec<_>>(),
    );
    assert_eq!(short.len(), 100);
    assert_eq!(short.first().unwrap().trading_day, 0);
    assert_eq!(short.last().unwrap().trading_day, 99);

    let path = session.market_price_path_observations().unwrap();

    assert_eq!(path[&code].two_hundred_fifty_day.available_span, 250);
    assert!(path[&code].two_hundred_fifty_day.return_ratio.is_some());
}

#[test]
fn closing_day_keeps_history_beyond_the_preset_window() {
    let code = StockId(0);
    let mut session = GameSession::new(quote_setup(0), 120).unwrap();
    let first = session.state.candle_book.histories()[&code][0].clone();
    let previous = session.state.candle_book.histories()[&code].len();
    let closed = DailyCandle {
        time: 0,
        ..session.state.candle_book.histories()[&code]
            .last()
            .unwrap()
            .clone()
    };
    session.state.candle_book.set_active(code, closed.clone());

    session.commit_active_daily_candles();

    assert_eq!(
        session.state.candle_book.histories()[&code].len(),
        previous + 1
    );
    assert_eq!(session.state.candle_book.histories()[&code][0], first);
    assert_eq!(
        session.state.candle_book.histories()[&code].last(),
        Some(&closed)
    );
    assert_eq!(session.snapshot().daily_candles[&code].len(), previous + 1);
}

#[test]
fn realized_profit_can_make_cost_return_unavailable_without_breaking_observation() {
    let code = StockId(0);
    let account = AccountId(1);
    let mut session = GameSession::new(retail_quote_setup(), 121).unwrap();
    let config = session.state.setup.config.clone();
    let holder = session.fixture_account_mut(&account).unwrap();
    holder
        .grant_position(code, 1_000, Money::from_cents(1_000))
        .unwrap();
    holder
        .apply_sell(&config, code, Money::from_cents(2_000), 500)
        .unwrap();
    session.observe_retail_experience(&[account]).unwrap();

    let risks = session.account_risk_observations_for(&[account]);
    let position = &risks[&account].positions[&code];

    assert_eq!(position.unrealized_return, None);
    assert!(position.equity_weight.is_some());
}

#[test]
fn initial_attention_candidates_are_individually_distributed() {
    let mut setup = quote_setup(0);
    setup.npcs.retail_count = 60;
    setup.npcs.inst_count = 0;
    let session = GameSession::new(setup, 0xA77E_7710).unwrap();
    let candidate_ticks: BTreeSet<u64> = session
        .state
        .npc_attention
        .values()
        .map(|state| state.next_attention_candidate_tick)
        .collect();

    assert!(candidate_ticks.len() > 1);
    assert!(candidate_ticks.iter().any(|tick| *tick > 0));
}
