use super::*;

/// 分域合同标准夹具：2 账户 × 3 股、空决策脚本；预置在途/成本基/
/// 曾持有素材（即时域各族的合法应用前提——如 foreign_active>0 才有
/// Closed 的 F3 减、pending_sell>0 才有卖腿 fill 的 F2 减）。
fn domain_harness() -> GroupState {
    let mut a0 = GroupAccount::new(10_000_000, 3);
    a0.shares[0] = 500;
    a0.pending_sell_qty[0] = 200;
    a0.foreign_active[0] = 1;
    let mut a1 = GroupAccount::new(5_000_000, 3);
    a1.shares[2] = 80;
    a1.buy_purse_held_cents = 60_000;
    a1.ever_held[0] = true;
    GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![a0, a1],
        chunk: 8,
        lot: 100,
        config: Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_t, _r| TickPlan::default()),
    })
}

/// 卖腿成交事实（owner=组 0 位 0；经历转移/成本基的 Sell 路径素材）。
fn sell_fill(qty: u64) -> FillFact {
    FillFact {
        order: (0, 7),
        owner: (0, 0),
        side: Side::Sell,
        price: 1000,
        qty,
        commission: 5,
        stamp_tax: 1,
        transfer_fee: 1,
    }
}

fn test_moment() -> crate::experience::ExperienceMoment {
    crate::experience::ExperienceMoment {
        civil_date: crate::CivilDate::from_iso("2026-01-05").unwrap(),
        market_minute: 0,
        trading_day: 0,
    }
}

#[test]
fn exit_basis_tracks_each_preceding_fill() {
    let mut state = domain_harness();
    Arc::make_mut(&mut state.accounts[0]).invested_cents[0] = 700_000;
    let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
    personal.retail_experience = Some(crate::RetailExperienceState::without_equity_reference());
    state.belief_states = vec![Some(personal), None];
    state.belief_dirty = vec![false; 2];
    let before = state.state_hash();
    let batch = DeskBatch {
        repurchase: Vec::new(),
        stock: 0,
        tick: 1,
        round: 0,
        entities: Vec::new(),
        fills: vec![sell_fill(100), sell_fill(100)],
        receipts: Vec::new(),
    };
    state.apply_batch_immediate(batch, 1, 0).expect("成交落账");
    assert_eq!(
        state.fill_before[&(0, 0)],
        (700, Some(Money::from_cents(1000)), -700_000)
    );
    assert_eq!(state.fill_orders[&(0, 0, 1, (0, 7))], (200, 200_000, 14));
    state.rollback();
    assert_eq!(state.state_hash(), before, "Abort 恢复成本基和持仓");
}

#[test]
fn retail_fills_update_experience_and_abort_restores_it() {
    let mut state = domain_harness();
    Arc::make_mut(&mut state.accounts[0]).invested_cents[0] = 700_000;
    let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
    let mut experience = crate::RetailExperienceState::without_equity_reference();
    experience
        .initialize_holding_dated(
            &crate::StockId(0),
            Some(Money::from_cents(1000)),
            Money::from_cents(1000),
            test_moment(),
        )
        .unwrap();
    personal.retail_experience = Some(experience);
    state.belief_states = vec![Some(personal.clone()), None];
    state.belief_dirty = vec![false; 2];
    let before = state.state_hash();
    let mut buy = sell_fill(100);
    buy.side = Side::Buy;
    buy.order = (0, 8);
    buy.price = 2000;
    let mut sell = sell_fill(100);
    sell.price = 900;
    state
        .apply_batch_immediate(
            DeskBatch {
                repurchase: Vec::new(),
                stock: 0,
                tick: 1,
                round: 0,
                entities: vec![Entity::BoughtShares { local: 0, qty: 100 }],
                fills: vec![buy, sell],
                receipts: Vec::new(),
            },
            1,
            0,
        )
        .unwrap();
    state.apply_deferred().unwrap();
    state.flush_personal_fills(test_moment()).unwrap();
    let experience = state.belief_states[0]
        .as_ref()
        .unwrap()
        .retail_experience
        .as_ref()
        .unwrap();
    assert_eq!(
        experience.stocks[&crate::StockId(0)].last_buy_price,
        Some(Money::from_cents(2000))
    );
    assert_eq!(
        experience.consecutive_failed_buys, 1,
        "部分卖出价格低于批前成本"
    );
    assert_eq!(experience.feedback.failure_events.len(), 1);
    state.rollback();
    assert_eq!(state.belief_states[0], Some(personal));
    assert_eq!(state.accounts[0].invested_cents[0], 700_000);
    assert_eq!(state.accounts[0].recovered_cents[0], 0);
    assert_eq!(state.accounts[0].pending_sell_qty[0], 200);
    assert_eq!(state.state_hash(), before);
}

#[test]
fn retail_partial_fills_and_exit_count_one_sell_order() {
    let mut state = domain_harness();
    let account = Arc::make_mut(&mut state.accounts[0]);
    account.shares[0] = 0;
    account.pending_sell_qty[0] = 200;
    account.invested_cents[0] = 200_000;
    let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
    let mut experience = crate::RetailExperienceState::without_equity_reference();
    experience
        .record_fill_dated(
            &crate::StockId(0),
            Side::Buy,
            Money::from_cents(1000),
            0,
            200,
            None,
            Some(3),
            test_moment(),
        )
        .unwrap();
    experience.consecutive_failed_buys = 2;
    personal.retail_experience = Some(experience);
    state.belief_states = vec![Some(personal.clone()), None];
    state.belief_dirty = vec![false; 2];
    let mut fill = sell_fill(100);
    fill.price = 1200;
    state
        .apply_batch_immediate(
            DeskBatch {
                repurchase: Vec::new(),
                stock: 0,
                tick: 1,
                round: 0,
                entities: Vec::new(),
                fills: vec![fill, fill],
                receipts: Vec::new(),
            },
            1,
            0,
        )
        .unwrap();
    state.apply_deferred().unwrap();
    state.flush_personal_fills(test_moment()).unwrap();
    let experience = state.belief_states[0]
        .as_ref()
        .unwrap()
        .retail_experience
        .as_ref()
        .unwrap();
    assert_eq!(experience.consecutive_failed_buys, 1);
    assert!(experience.stocks[&crate::StockId(0)]
        .cooldown_until_market_minute
        .is_some());
    state.rollback();
    assert_eq!(state.belief_states[0], Some(personal));
}

#[test]
fn retail_same_order_multiround_uses_average_and_dated_feedback() {
    let mut state = domain_harness();
    let account = Arc::make_mut(&mut state.accounts[0]);
    account.shares[0] = 0;
    account.pending_sell_qty[0] = 200;
    account.invested_cents[0] = 200_000;
    let date = crate::CivilDate::from_iso("2026-01-05").unwrap();
    state.cur_tick = 1;
    state.snapshot = Some(Arc::new(TickSnapshot {
        repurchase_eligibility: Default::default(),
        calendar: crate::runtime::calendar_test_support::open_tick(1, 240, 0, 0, 3, date),
        tick: 1,
        market_minute: 0,
        civil_date: date,
        stocks: Arc::new(Vec::new()),
    }));
    let moment = crate::experience::ExperienceMoment {
        civil_date: date,
        market_minute: 0,
        trading_day: 0,
    };
    let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
    let mut experience = crate::RetailExperienceState::without_equity_reference();
    experience
        .record_fill_dated(
            &crate::StockId(0),
            Side::Buy,
            Money::from_cents(1000),
            0,
            200,
            None,
            Some(3),
            moment,
        )
        .unwrap();
    experience.consecutive_failed_buys = 1;
    personal.retail_experience = Some(experience);
    state.belief_states = vec![Some(personal.clone()), None];
    state.belief_dirty = vec![false; 2];
    for (round, price) in [(0, 1100), (1, 900)] {
        let mut fill = sell_fill(100);
        fill.price = price;
        state
            .apply_batch_immediate(
                DeskBatch {
                    repurchase: Vec::new(),
                    stock: 0,
                    tick: 1,
                    round,
                    entities: Vec::new(),
                    fills: vec![fill],
                    receipts: Vec::new(),
                },
                1,
                round,
            )
            .unwrap();
        state.apply_deferred().unwrap();
    }
    let moment = state.fill_tick_moment().unwrap();
    assert_eq!(
        moment.market_minute, 0,
        "连续竞价成交使用本拍开始时的市场分钟"
    );
    let mut expected = personal.retail_experience.clone().unwrap();
    expected
        .record_fill_dated(
            &crate::StockId(0),
            Side::Sell,
            Money::from_cents(1000),
            200,
            0,
            Some(Money::from_cents(1000)),
            Some(order_id_of(&(0, 7)).0),
            moment,
        )
        .unwrap();
    state.flush_personal_fills(moment).unwrap();
    let experience = state.belief_states[0]
        .as_ref()
        .unwrap()
        .retail_experience
        .as_ref()
        .unwrap();
    assert_eq!(experience.consecutive_failed_buys, 1);
    assert_eq!(experience, &expected);
    assert!(!experience.feedback.stocks.contains_key(&crate::StockId(0)));
    assert_eq!(experience.feedback.exit_records.len(), 1);
    state.rollback();
    assert_eq!(state.belief_states[0], Some(personal));
}

#[test]
fn retail_first_buy_creates_dated_epoch_and_abort_removes_it() {
    let mut state = domain_harness();
    let account = Arc::make_mut(&mut state.accounts[0]);
    account.shares[0] = 0;
    account.pending_sell_qty[0] = 0;
    let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
    personal.retail_experience = Some(crate::RetailExperienceState::without_equity_reference());
    state.belief_states = vec![Some(personal.clone()), None];
    state.belief_dirty = vec![false; 2];
    let mut fill = sell_fill(100);
    fill.side = Side::Buy;
    state
        .apply_batch_immediate(
            DeskBatch {
                repurchase: Vec::new(),
                stock: 0,
                tick: 1,
                round: 0,
                entities: vec![Entity::BoughtShares { local: 0, qty: 100 }],
                fills: vec![fill],
                receipts: Vec::new(),
            },
            1,
            0,
        )
        .unwrap();
    state.apply_deferred().unwrap();
    state.flush_personal_fills(test_moment()).unwrap();
    let experience = state.belief_states[0]
        .as_ref()
        .unwrap()
        .retail_experience
        .as_ref()
        .unwrap();
    assert!(experience.feedback.stocks.contains_key(&crate::StockId(0)));
    assert_eq!(
        experience.stocks[&crate::StockId(0)].last_buy_order_id,
        Some(order_id_of(&fill.order).0)
    );
    state.rollback();
    assert_eq!(state.belief_states[0], Some(personal));
}

/// 合同 2：等待窗即时相部分应用后 Abort——delta 可交换性保证全冲回
/// 恒等拍前态（端到端验证分域数学基础；批 1 桩形态=红：等待窗不应用
/// ⇒ 状态无变化 ⇒ 第一断言红）。两个到达序（b1→b2 与 b2→b1）都必须
/// 精确恢复——任意批到达序与决策段记录交错无害的判别面。
#[test]
fn eager_partial_apply_abort_rolls_back() {
    // 批 1：F1（CashRefund 现金+占用/BoughtShares 持仓+冻结）+
    // F2（RefundedShares 卖余量+持仓、sell fill 成本基/卖余量）+
    // F3（Closed 在途减）+F4/F5/F6 延迟载荷（RefundedShares 曾持有
    // 复位/拒收释放——延迟相重放，Abort 不得触碰）。
    let b1 = DeskBatch {
        repurchase: Vec::new(),
        stock: 0,
        tick: 1,
        round: 0,
        entities: vec![
            Entity::CashRefund {
                local: 1,
                amount: 7_000,
            },
            Entity::BoughtShares { local: 0, qty: 100 },
            Entity::RefundedShares { local: 1, qty: 30 },
            Entity::Closed {
                local: 0,
                order_serial: 1,
            },
        ],
        fills: vec![sell_fill(50)],
        receipts: vec![super::super::DeskReceipt {
            order: (0, 9),
            owner: (0, 0),
            kind: super::super::ReceiptKind::PriceOutOfBand,
        }],
    };
    // 批 2：买腿 fill（owner=组 0 位 1——BuyPurseHeld F2 减实付）+
    // CashProceeds（F1 加）。
    let b2 = DeskBatch {
        repurchase: Vec::new(),
        stock: 1,
        tick: 1,
        round: 0,
        entities: vec![Entity::CashProceeds {
            local: 0,
            amount: 99_400,
        }],
        fills: vec![FillFact {
            order: (1, 3),
            owner: (0, 1),
            side: Side::Buy,
            price: 1000,
            qty: 30,
            commission: 0,
            stamp_tax: 0,
            transfer_fee: 0,
        }],
        receipts: Vec::new(),
    };
    for order in [0u8, 1] {
        let mut state = domain_harness();
        state.cur_tick = 1;
        state.cur_round = 0;
        let hash_before = state.state_hash();
        let (first, second) = if order == 0 {
            (b1.clone(), b2.clone())
        } else {
            (b2.clone(), b1.clone())
        };
        state
            .apply_batch_immediate(first, 1, 0)
            .expect("即时相批 1 防御通过");
        state
            .apply_batch_immediate(second, 1, 0)
            .expect("即时相批 2 防御通过");
        assert_ne!(
            state.state_hash(),
            hash_before,
            "等待窗即时相必须已落账（到达序 {order}）——分域批 1 红证锚"
        );
        assert!(
            !state.staging_deferred.is_empty(),
            "延迟载荷（F4/F5/F6）须暂存 staging_deferred（到达序 {order}）"
        );
        // Abort：逆序全回放——部分应用的即时域精确冲回拍前态。
        state.rollback();
        assert_eq!(
            state.state_hash(),
            hash_before,
            "Abort 全冲回=拍前态（delta 可交换性，到达序 {order}）"
        );
        assert!(
            state.staging_deferred.is_empty(),
            "Abort 清空延迟载荷（到达序 {order}）"
        );
        // state_hash 不覆盖的成本基/曾持有位：字段级补充断言。
        assert_eq!(state.accounts[0].invested_cents.as_slice(), &[0, 0, 0]);
        assert_eq!(state.accounts[0].recovered_cents.as_slice(), &[0, 0, 0]);
        assert!(
            state.accounts[1].ever_held[0],
            "RefundedShares 的曾持有复位属延迟域——即时相/Abort 均不得触碰"
        );
    }
}

/// 合同 3（数学性质守卫）：F1/F2/F3 记录集按两个不同交错序"应用+记录"，
/// rollback（逆序回放）都必须恢复初始态——delta 逆减族对全应用封闭，
/// 日志序任意交错无害。这是"批次 delta 与决策段 delta 交错"的分域
/// 基础（设计稿 §1）；未来若把序敏感族混进即时域，此守卫先红。
#[test]
fn delta_undo_shuffled_replay_equivalence() {
    /// 与 rollback 逆算子对称的正向应用（测试专用——只覆盖即时域三族）。
    fn apply_forward(state: &mut GroupState, entry: &GroupUndo) {
        match entry {
            GroupUndo::Cash { local, delta } => {
                std::sync::Arc::make_mut(&mut state.accounts[*local as usize]).cash += delta;
            }
            GroupUndo::Shares {
                local,
                stock,
                delta,
            } => {
                let slot = &mut std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                    .shares[*stock as usize];
                *slot = (i128::from(*slot) + *delta) as u64;
            }
            GroupUndo::ForeignActive {
                local,
                stock,
                delta,
            } => {
                let slot = &mut std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                    .foreign_active[*stock as usize];
                *slot = (i64::from(*slot) + i64::from(*delta)) as u32;
            }
            GroupUndo::Frozen {
                local,
                stock,
                delta,
            } => {
                let slot = &mut std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                    .frozen_today[*stock as usize];
                *slot = (i128::from(*slot) + *delta) as u64;
            }
            GroupUndo::CostBasis {
                local,
                stock,
                d_invested,
                d_recovered,
            } => {
                let acct = std::sync::Arc::make_mut(&mut state.accounts[*local as usize]);
                acct.invested_cents[*stock as usize] += d_invested;
                acct.recovered_cents[*stock as usize] += d_recovered;
            }
            GroupUndo::PendingSell {
                local,
                stock,
                delta,
            } => {
                let slot = &mut std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                    .pending_sell_qty[*stock as usize];
                *slot = (i128::from(*slot) + *delta) as u64;
            }
            GroupUndo::BuyPurseHeld { local, delta } => {
                std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                    .buy_purse_held_cents += delta;
            }
            other => panic!("合同 3 只覆盖即时域三族（F1/F2/F3），收到 {other:?}"),
        }
    }
    // 记录集：全族覆盖+同键多条（同账户同股的重复 delta 是交错判别面）。
    // 取值保证任意应用前缀不触底（pending/占用初始垫高）。
    let entries: Vec<GroupUndo> = vec![
        GroupUndo::Cash {
            local: 0,
            delta: -50_000,
        },
        GroupUndo::Cash {
            local: 1,
            delta: 7_000,
        },
        GroupUndo::Shares {
            local: 0,
            stock: 0,
            delta: 100,
        },
        GroupUndo::Shares {
            local: 0,
            stock: 0,
            delta: -40,
        },
        GroupUndo::Shares {
            local: 1,
            stock: 2,
            delta: 30,
        },
        GroupUndo::ForeignActive {
            local: 0,
            stock: 0,
            delta: 1,
        },
        GroupUndo::ForeignActive {
            local: 0,
            stock: 0,
            delta: -1,
        },
        GroupUndo::Frozen {
            local: 1,
            stock: 1,
            delta: 55,
        },
        GroupUndo::CostBasis {
            local: 0,
            stock: 0,
            d_invested: 100_000,
            d_recovered: 0,
        },
        GroupUndo::CostBasis {
            local: 0,
            stock: 0,
            d_invested: 0,
            d_recovered: 60_000,
        },
        GroupUndo::PendingSell {
            local: 0,
            stock: 0,
            delta: 100,
        },
        GroupUndo::PendingSell {
            local: 0,
            stock: 0,
            delta: -40,
        },
        GroupUndo::BuyPurseHeld {
            local: 1,
            delta: -7_000,
        },
        GroupUndo::BuyPurseHeld {
            local: 0,
            delta: 50_000,
        },
    ];
    // 固定交错置换（决策段/批次记录交错的形态模拟——非逆序非原序）。
    let interleave: [usize; 14] = [7, 0, 13, 3, 8, 1, 9, 4, 10, 2, 11, 5, 12, 6];
    for (label, permutation) in [("原序", None), ("交错序", Some(&interleave[..]))] {
        let mut state = domain_harness();
        state.cur_tick = 1;
        let hash_before = state.state_hash();
        let sequence: Vec<usize> = match permutation {
            None => (0..entries.len()).collect(),
            Some(perm) => perm.to_vec(),
        };
        for i in sequence {
            let entry = entries[i].clone();
            apply_forward(&mut state, &entry);
            state.undo.push(entry);
        }
        assert_ne!(
            state.state_hash(),
            hash_before,
            "夹具须产生状态变更（{label}）"
        );
        state.rollback();
        assert_eq!(
            state.state_hash(),
            hash_before,
            "{label}日志逆序回放=初始态（delta 族可交换性守卫）"
        );
        // 成本基（state_hash 不覆盖域）字段级补充。
        assert_eq!(
            state.accounts[0].invested_cents.as_slice(),
            &[0, 0, 0],
            "{label} invested 冲回"
        );
        assert_eq!(
            state.accounts[0].recovered_cents.as_slice(),
            &[0, 0, 0],
            "{label} recovered 冲回"
        );
    }
}

#[test]
fn institutional_partial_buy_records_average_fees_and_rollback() {
    let mut state = domain_harness();
    let acct = Arc::make_mut(&mut state.accounts[0]);
    acct.shares[0] = 0;
    acct.pending_sell_qty[0] = 0;
    acct.buy_purse_held_cents = 200_212;
    let personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
    state.belief_states = vec![Some(personal.clone()), None];
    state.belief_dirty = vec![false; 2];
    let mut buy = sell_fill(100);
    buy.side = Side::Buy;
    buy.stamp_tax = 0;
    for (round, price) in [(0, 1000), (1, 1002)] {
        buy.price = price;
        state
            .apply_batch_immediate(
                DeskBatch {
                    repurchase: Vec::new(),
                    stock: 0,
                    tick: 1,
                    round,
                    entities: vec![Entity::BoughtShares { local: 0, qty: 100 }],
                    fills: vec![buy.clone()],
                    receipts: Vec::new(),
                },
                1,
                round,
            )
            .unwrap();
    }
    state.apply_deferred().unwrap();
    state.flush_personal_fills(test_moment()).unwrap();
    let code = crate::StockId(0);
    let memory = state.belief_states[0].as_ref().unwrap().belief.experience();
    assert_eq!(
        memory.stocks[&code].last_buy_price,
        Some(Money::from_cents(1001))
    );
    assert_eq!(
        memory.stocks[&code].last_buy_order_id,
        Some(order_id_of(&buy.order).0)
    );
    assert_eq!(
        memory.feedback.stocks[&code].institutional_fees_paid,
        Some(Money::from_cents(12))
    );
    assert!(state.belief_dirty[0]);
    state.rollback();
    assert_eq!(state.belief_states[0], Some(personal));
    assert_eq!(state.accounts[0].frozen_today[0], 0);
}

#[test]
fn institutional_exit_uses_unrounded_cost_and_all_fees() {
    for (invested, profit) in [(199_980, true), (199_981, false)] {
        let mut state = domain_harness();
        let acct = Arc::make_mut(&mut state.accounts[0]);
        acct.shares[0] = 0;
        acct.invested_cents[0] = invested;
        let code = crate::StockId(0);
        let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
        personal
            .belief
            .experience_mut()
            .record_institutional_fill_dated(
                &code,
                Side::Buy,
                Money::from_cents(999),
                0,
                200,
                Money::from_cents(5),
                false,
                4,
                test_moment(),
            )
            .unwrap();
        state.belief_states = vec![Some(personal), None];
        state.belief_dirty = vec![false; 2];
        let mut second = sell_fill(100);
        second.order = (0, 8);
        state
            .apply_batch_immediate(
                DeskBatch {
                    repurchase: Vec::new(),
                    stock: 0,
                    tick: 1,
                    round: 0,
                    entities: Vec::new(),
                    fills: vec![sell_fill(100), second],
                    receipts: Vec::new(),
                },
                1,
                0,
            )
            .unwrap();
        state.apply_deferred().unwrap();
        state.flush_personal_fills(test_moment()).unwrap();
        let memory = state.belief_states[0].as_ref().unwrap().belief.experience();
        assert!(!memory.feedback.stocks.contains_key(&code));
        assert_eq!(memory.feedback.exit_records.len(), 1);
        assert_eq!(memory.feedback.exit_records[0].realized_profit, profit);
    }
}

#[test]
fn flat_with_pending_bid_resets_basis_but_pending_sale_keeps_it() {
    for pending in [0, 100] {
        let mut state = domain_harness();
        let a = Arc::make_mut(&mut state.accounts[0]);
        a.shares[0] = 0;
        a.pending_sell_qty[0] = pending;
        a.foreign_active[0] = 1;
        a.invested_cents[0] = 121_854_432;
        a.recovered_cents[0] = 136_881_650;
        let basis = |s: &GroupState| {
            let acct = &s.accounts[0];
            (acct.invested_cents[0], acct.recovered_cents[0])
        };
        let before = basis(&state);
        state.clear_flat_cost_basis(&[(0, 0)]);
        assert_eq!(basis(&state), if pending == 0 { (0, 0) } else { before });
        state.rollback();
        assert_eq!(basis(&state), before);
    }
}

#[test]
fn average_buy_price_survives_partial_sale_and_rollback() {
    let mut s = domain_harness();
    let first = Some(Money::from_cents(1200));
    s.remember_buy(0, 0, 700, first, &sell_fill(200));
    assert_eq!(s.personal_cost(0, 0, 500, None), first);
    s.remember_buy(
        0,
        0,
        500,
        None,
        &FillFact {
            side: Side::Buy,
            price: 900,
            ..sell_fill(100)
        },
    );
    assert_eq!(
        s.personal_cost(0, 0, 600, None),
        Some(Money::from_cents(1150))
    );
    s.rollback();
    assert!(s.average_buys.is_empty());
}

#[test]
fn average_buy_resets_on_flat_before_reentry() {
    let mut s = domain_harness();
    s.remember_buy(0, 0, 200, Some(Money::from_cents(1200)), &sell_fill(200));
    s.remember_buy(
        0,
        0,
        0,
        None,
        &FillFact {
            side: Side::Buy,
            price: 740,
            ..sell_fill(300)
        },
    );
    assert_eq!(
        s.personal_cost(0, 0, 300, None),
        Some(Money::from_cents(740))
    );
}

fn average_buy_harness() -> GroupState {
    let mut state = domain_harness();
    let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
    personal.retail_experience = Some(crate::RetailExperienceState::without_equity_reference());
    state.belief_states = vec![Some(personal), None];
    state.belief_dirty = vec![false; 2];
    Arc::make_mut(&mut state.accounts[0]).invested_cents[0] = 700_000;
    state
}

#[test]
fn average_buy_partial_sales_leave_account_basis_intact() {
    let mut state = average_buy_harness();
    let before = state.state_hash();
    state
        .apply_batch_immediate(
            DeskBatch {
                repurchase: Vec::new(),
                stock: 0,
                tick: 1,
                round: 0,
                entities: vec![Entity::CashProceeds {
                    local: 0,
                    amount: 189_986,
                }],
                fills: vec![
                    FillFact {
                        price: 940,
                        ..sell_fill(100)
                    },
                    FillFact {
                        price: 960,
                        ..sell_fill(100)
                    },
                ],
                receipts: Vec::new(),
            },
            1,
            0,
        )
        .unwrap();
    let account = &state.accounts[0];
    assert_eq!(account.cash, 10_189_986);
    assert_eq!(account.shares[0], 500);
    assert_eq!(account.pending_sell_qty[0], 0);
    let accounting = crate::account::Position::from_restored_parts(
        account.shares[0],
        0,
        account.invested_cents[0],
        account.recovered_cents[0],
    )
    .cost_price();
    assert_eq!(accounting, Some(Money::from_cents(1020)));
    assert_eq!(
        state.personal_cost(0, 0, 500, accounting),
        Some(Money::from_cents(1000))
    );
    state.rollback();
    assert_eq!(state.state_hash(), before);
    assert!(state.average_buys.is_empty());
}

#[test]
fn average_buy_uses_actual_fill_order_and_counts_pending_shares() {
    for (buy_first, expected) in [(false, 1010), (true, 1008)] {
        let mut state = average_buy_harness();
        Arc::make_mut(&mut state.accounts[0]).buy_purse_held_cents = 106_006;
        let before = state.state_hash();
        let buy = FillFact {
            side: Side::Buy,
            price: 1060,
            order: (0, 8),
            stamp_tax: 0,
            ..sell_fill(100)
        };
        let sell = FillFact {
            price: 950,
            ..sell_fill(200)
        };
        state
            .apply_batch_immediate(
                DeskBatch {
                    repurchase: Vec::new(),
                    stock: 0,
                    tick: 1,
                    round: 0,
                    entities: vec![
                        Entity::BoughtShares { local: 0, qty: 100 },
                        Entity::CashProceeds {
                            local: 0,
                            amount: 189_993,
                        },
                    ],
                    fills: if buy_first {
                        vec![buy, sell]
                    } else {
                        vec![sell, buy]
                    },
                    receipts: Vec::new(),
                },
                1,
                0,
            )
            .unwrap();
        let account = &state.accounts[0];
        assert_eq!(account.shares[0], 600);
        assert_eq!(account.frozen_today[0], 100);
        assert_eq!(account.pending_sell_qty[0], 0);
        assert_eq!(account.buy_purse_held_cents, 0);
        assert_eq!(account.invested_cents[0], 806_000);
        assert_eq!(account.recovered_cents[0], 190_000);
        assert_eq!(account.cash, 10_189_993);
        assert_eq!(
            state.personal_cost(0, 0, 600, None),
            Some(Money::from_cents(expected))
        );
        state.rollback();
        assert_eq!(state.state_hash(), before);
        assert!(state.average_buys.is_empty());
    }
}

#[test]
fn average_buy_keeps_subcent_precision_and_isolates_missing_history() {
    let mut state = domain_harness();
    let buy = FillFact {
        side: Side::Buy,
        price: 1001,
        stamp_tax: 0,
        ..sell_fill(100)
    };
    let seed = Some(Money::from_cents(1000));
    state.remember_buy(0, 0, 100, seed, &buy);
    assert_eq!(state.personal_cost(0, 0, 200, None), seed);
    state.remember_buy(0, 0, 200, seed, &buy);
    assert_eq!(
        state.personal_cost(0, 0, 300, None),
        Some(Money::from_cents(1001))
    );
    state.remember_buy(0, 1, 100, None, &buy);
    assert_eq!(state.personal_cost(0, 1, 200, seed), None);
    assert_eq!(state.personal_cost(1, 0, 100, seed), seed);
    assert_eq!(state.personal_cost(0, 0, 0, seed), None);
}

#[test]
fn average_buy_committed_memory_drives_summary_and_next_trade() {
    let mut state = average_buy_harness();
    let before = state.state_hash();
    let stock = crate::StockId(0);
    state.belief_states[0].as_mut().unwrap().retail_experience.as_mut().unwrap()
        .stocks.entry(stock).or_default().average_buy_nano_cents = Some(1_002_500_000_000);
    assert_ne!(before, state.state_hash());
    let accounting = Some(Money::from_cents(1400));
    assert_eq!(state.personal_cost(0, 0, 500, accounting), Some(Money::from_cents(1002)));
    state.remember_buy(0, 0, 500, accounting, &sell_fill(100));
    assert_eq!(state.personal_cost(0, 0, 400, accounting), Some(Money::from_cents(1002)));
}

#[test]
fn average_buy_wire_rejects_invalid_values_and_clears_on_reduction() {
    let mut e = crate::RetailExperienceState::without_equity_reference();
    let code = crate::StockId(0);
    let p = Money::from_cents(1000);
    e.initialize_holding(&code, Some(p), p, 0).unwrap();
    let mut wire = serde_json::to_value(&e.stocks[&code]).unwrap();
    for bad in [serde_json::json!("0"), serde_json::json!("01"), serde_json::json!("1"),
                serde_json::json!("9223372036854775807000000001"), serde_json::json!(null)] {
        wire["average_buy_nano_cents"] = bad;
        assert!(serde_json::from_value::<crate::experience::RetailStockExperience>(wire.clone()).is_err());
    }
    e.stocks.get_mut(&code).unwrap().average_buy_nano_cents = Some(1_002_500_000_000);
    e.reanchor_holding_prices(&code, 3, 4).unwrap();
    assert_eq!(e.stocks[&code].average_buy_nano_cents, Some(751_875_000_000));
    let before = e.clone();
    assert!(e.reanchor_holding_prices(&code, 1, 2000).is_err());
    assert_eq!(e, before);
    e.end_holding_after_share_reduction(&code);
    assert_eq!(e.stocks[&code].average_buy_nano_cents, None);
}

#[test]
fn average_buy_large_edited_positions_preserve_precision() {
    let mut state = average_buy_harness();
    let price = i64::MAX - 1;
    state.remember_buy(0, 0, u64::MAX - 100, Some(Money::from_cents(price)),
        &FillFact {side: Side::Buy, price: 1000, ..sell_fill(100)});
    assert_eq!(state.personal_cost(0, 0, u64::MAX, None), Some(Money::from_cents(price - 50)));
}

#[test]
fn average_buy_follows_experience_taken_for_decision() {
    let mut state = average_buy_harness();
    let stock = crate::StockId(0);
    let mut experience = state.belief_states[0]
        .take().unwrap().retail_experience.unwrap();
    let row = experience.stocks.entry(stock).or_default();
    row.entry_reference_price = Some(Money::from_cents(900));
    row.average_buy_nano_cents = Some(1_002_500_000_001);
    for net in [Some(Money::from_cents(-300)), None, Some(Money::from_cents(1500))] {
        assert_eq!(state.review_cost(0, 0, 500, net, &experience), Some(Money::from_cents(1003)));
    }
    assert_eq!(state.review_cost(0, 0, 0, None, &experience), None);
    experience.stocks.get_mut(&stock).unwrap().average_buy_nano_cents = None;
    assert_eq!(state.review_cost(0, 0, 500, None, &experience), Some(Money::from_cents(900)));
}
