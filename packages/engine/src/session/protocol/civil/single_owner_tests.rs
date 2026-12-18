//! 架构项 #6 的生产入口红测：一批有类型事件记录（EventFact）单 owner 贯穿
//! producer → outbox → candidate → commit → frame/civil → wire。
//!
//! 真实 GameSession→ProtocolSession 入口验证：
//! 1. 一记录贯穿：wire 上每条事件只随事实记录出现一次，没有独立 events 数组，
//!    事实记录也没有 canonical payload 字符串；
//! 2. 多股任意到达：所有已发布事实的 StableKey 全局唯一、seq 覆盖精确连续；
//! 3. 三权限集合不串：公司事实、公开披露与 NPC 本人获知保持不同可见集合；
//! 4. 失败无污染：tick 失败不发布任何事实，authority 可从 checkpoint 重试；
//! 5. save/restore/wire：往返后事实记录字段完整（key 全字段 + 事件载荷）。

use crate::session::{Event, GameSession, StepFatal};

/// 双股票 + 散户/机构 NPC 的最小生产配置。
fn two_stock_setup() -> crate::SessionSetup {
    use crate::*;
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
        stocks: vec![
            StockSpec {
                code: StockCode("600101".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(1000),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.1,
                tick: Money::from_cents(1),
                total_shares: 1_000_000,
                float_shares: 0,
            },
            StockSpec {
                code: StockCode("600102".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(2000),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.1,
                tick: Money::from_cents(1),
                total_shares: 1_000_000,
                float_shares: 0,
            },
        ],
        npcs: NpcSetup {
            retail_count: 2,
            inst_count: 1,
            hot_count: 0,
            retail_cash_median: Money::ZERO,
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
                lookback: 3,
                trend_threshold: 0.02,
                order_size: 100,
            },
        },
        ticks_per_day: 8,
        auction_ticks: 0,
        closing_auction_ticks: 0,
        history_len: 5,
        t1_enabled: true,
        float_allocation: FloatAllocation::random(),
        start_date: CivilDate::from_iso("2030-01-02").unwrap(),
        simulation_policy_id: SIMULATION_POLICY_ID.into(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    }
}

/// 1. 一记录贯穿：wire JSON 不再有独立 events 数组，事实记录没有 canonical_payload。
#[test]
fn wire_serializes_each_event_exactly_once_inside_its_fact() {
    let mut session = super::ProtocolSession::new(two_stock_setup(), 61).unwrap();
    let frame = session.step_frame().unwrap();
    let wire = serde_json::to_value(&frame).unwrap();

    assert!(
        wire.get("events").is_none(),
        "TickFrame wire 不得再冗余序列化独立 events 数组；事件只应随 facts 记录出现一次"
    );
    let facts = wire
        .get("facts")
        .and_then(|facts| facts.as_array())
        .expect("TickFrame wire 必须携带 facts");
    assert!(!facts.is_empty(), "首个 tick 至少应有一条价格事实");
    for fact in facts {
        assert!(
            fact.get("canonical_payload").is_none(),
            "事实记录不得再携带 canonical payload 字符串"
        );
        assert!(
            fact.get("event").is_some() && fact.get("key").is_some(),
            "事实记录必须由 key 与 event 组成"
        );
    }
}

/// 2. 多股任意到达：单 tick 内全部事实 key 唯一，跨 tick 的 (seq_from, seq_to] 覆盖精确。
#[test]
fn multi_stock_facts_keep_unique_keys_and_exact_coverage_across_ticks() {
    use std::collections::BTreeSet;

    let mut session = super::ProtocolSession::new(two_stock_setup(), 62).unwrap();
    let mut covered: BTreeSet<u64> = BTreeSet::new();
    for _ in 0..4 {
        let mut tick_keys = BTreeSet::new();
        let frame = session.step_frame().unwrap();
        frame.validate().unwrap();
        let mut arbitrary_arrival = (*frame).clone();
        arbitrary_arrival.facts.reverse();
        arbitrary_arrival.validate().unwrap();
        let mut duplicate_arrival = arbitrary_arrival;
        duplicate_arrival.facts[1] = duplicate_arrival.facts[0].clone();
        assert!(
            duplicate_arrival.validate().is_err(),
            "多股真实 producer 输出仍须按 typed key 检出重复"
        );
        assert_eq!(
            frame.seq_from,
            covered.iter().next_back().copied().unwrap_or(0)
        );
        for fact in &frame.facts {
            assert!(
                tick_keys.insert(fact.key.clone()),
                "同一 tick 内事实 key 必须唯一：{:?}",
                fact.key
            );
            let seq = fact.event.seq();
            assert!(seq > frame.seq_from && seq <= frame.seq_to);
            assert!(covered.insert(seq), "事件 seq 不得重复：{seq}");
        }
    }
}

/// 3. 三权限集合不串：公开披露集合 == refresh.public_publication_ids；
///    NPC 本人获知不改变公开集合；披露事件只引用公开集合中的 id。
#[test]
fn disclosure_public_index_and_private_acquisition_stay_separate() {
    let mut setup = two_stock_setup();
    setup.start_date = crate::CivilDate::from_iso("2030-01-01").unwrap();
    let mut session = GameSession::new(setup.clone(), 63).unwrap();
    let mut acquired = GameSession::new(setup, 63).unwrap();
    // 公司经营事实的变化不等于已经公开，也不等于某个 NPC 已获知。
    let public_before = acquired.state.library.all_publication_ids().unwrap();
    let business_before = acquired.business_state_hash().unwrap();
    let date = acquired.civil_date();
    let shock = crate::company::ActiveShock {
        kind: crate::company::ShockKind::ContractWon,
        amplitude_bp: 1000,
        starts_on: date,
        expires_on: date.next().unwrap(),
    };
    std::sync::Arc::make_mut(
        &mut acquired
            .state
            .companies
            .legacy_mut()
            .expect("此调用仅用于 Legacy 公司状态")
            .operations,
    )
    .apply_company_shock(&crate::company::CompanyId(0), shock.clone())
    .unwrap();
    std::sync::Arc::make_mut(
        &mut session
            .state
            .companies
            .legacy_mut()
            .expect("此调用仅用于 Legacy 公司状态")
            .operations,
    )
    .apply_company_shock(&crate::company::CompanyId(0), shock)
    .unwrap();
    assert_ne!(acquired.business_state_hash().unwrap(), business_before);
    assert_eq!(
        acquired.state.library.all_publication_ids().unwrap(),
        public_before
    );
    let public_id = *acquired
        .state
        .library
        .all_publication_ids()
        .unwrap()
        .first()
        .unwrap();
    let owner = *acquired.state.belief_participants.keys().next().unwrap();
    let mut private = crate::information::NpcInformationState::new(owner);
    private
        .record_acquisition(
            owner,
            &acquired.state.library,
            public_id,
            crate::calendar::CivilInstant::new(acquired.civil_date(), 0).unwrap(),
        )
        .unwrap();
    *acquired
        .state
        .belief_participants
        .get_mut(&owner)
        .unwrap()
        .information_mut() = private;

    // 从真实 GameSession 装配到 ProtocolSession；不使用伪造 frame 代替生产发布。
    let now = crate::calendar::CivilInstant::new(acquired.civil_date(), 0).unwrap();
    let viewer = crate::information::NpcObservationContext::new(
        owner,
        acquired.state.belief_participants[&owner].information(),
        &acquired.state.library,
        &(),
    )
    .unwrap();
    assert!(viewer.report(public_id).is_ok() || viewer.announcement(public_id).is_ok());
    let outsider_id = crate::AccountId(owner.0 + 1);
    *acquired
        .state
        .belief_participants
        .get_mut(&outsider_id)
        .unwrap()
        .information_mut() = crate::information::NpcInformationState::new(outsider_id);
    let outsider = crate::information::NpcObservationContext::new(
        outsider_id,
        acquired.state.belief_participants[&outsider_id].information(),
        &acquired.state.library,
        &(),
    )
    .unwrap();
    assert!(outsider.report(public_id).is_err() && outsider.announcement(public_id).is_err());
    assert!(
        acquired.state.library.report(public_id, now).is_ok()
            || acquired.state.library.announcement(public_id, now).is_ok()
    );
    let mut session = super::ProtocolSession::from_game(session, None);
    let mut acquired = super::ProtocolSession::from_game(acquired, None);
    let update = session.end_civil_day_update().unwrap();
    let acquired_update = acquired.end_civil_day_update().unwrap();
    update.validate().unwrap();

    // NPC 本人获知不得改变公开披露集合。
    assert_eq!(
        update.refresh.public_publication_ids,
        acquired_update.refresh.public_publication_ids
    );
    // 必须真的经过披露分支；空集合不能冒充权限边界已经覆盖。
    let disclosures = update
        .facts
        .iter()
        .filter(|fact| matches!(fact.event, Event::CompanyDisclosurePublished { .. }))
        .count();
    assert!(
        disclosures > 0,
        "本例必须产生真实 CompanyDisclosurePublished 事实"
    );
    assert_eq!(
        disclosures,
        acquired_update
            .facts
            .iter()
            .filter(|fact| matches!(fact.event, Event::CompanyDisclosurePublished { .. }))
            .count()
    );
    // 披露事件只能引用公开集合中的 id。
    for fact in &update.facts {
        if let Event::CompanyDisclosurePublished { publication_id, .. } = &fact.event {
            assert!(update
                .refresh
                .public_publication_ids
                .contains(&publication_id.value().to_string()));
        }
    }
}

/// 4. 失败无污染：注入 StepFatal 后 step_frame 失败且不发布任何事实；
///    回滚 checkpoint 后重试成功，seq 从失败前的游标继续。
#[test]
fn failed_tick_publishes_no_facts_and_retries_from_untouched_cursor() {
    // 旧 serial 注入失败仍可机械重放；真实 runtime terminal 由独立边界测试覆盖。
    let mut session = super::ProtocolSession::new(two_stock_setup(), 64).unwrap();
    let first = session
        .step_frame_with_commit_evidence()
        .map(|(frame, _)| frame)
        .unwrap();
    let mut published = std::collections::BTreeSet::new();
    published.extend(
        first
            .facts
            .iter()
            .map(|fact| (first.tick, fact.key.clone())),
    );
    let checkpoint = session.checkpoint().unwrap();
    let before_seq = session.seq();

    session
        .state
        .game
        .inject_step_failure(StepFatal::InvariantViolation {
            description: "测试注入的失败".into(),
            location: "single_owner_tests".into(),
        });
    let failure = session
        .step_frame_with_commit_evidence()
        .map(|(frame, _)| frame)
        .unwrap_err();
    assert!(matches!(
        failure,
        StepFatal::InvariantViolation { ref description, .. } if description == "测试注入的失败"
    ));
    assert_eq!(session.seq(), before_seq, "失败不得推进权威 seq 游标");

    session.rollback(checkpoint).unwrap();
    let retry = session
        .step_frame_with_commit_evidence()
        .map(|(frame, _)| frame)
        .unwrap();
    retry.validate().unwrap();
    for fact in &retry.facts {
        assert!(
            published.insert((retry.tick, fact.key.clone())),
            "失败后的重试不得复用已发布 key：{:?}",
            fact.key
        );
    }
}

/// 5. save/restore/wire：恢复后的会话继续发布的事实字段完整，wire 往返不丢信息。
#[test]
fn restored_session_publishes_complete_facts_and_wire_roundtrips() {
    let mut session = super::ProtocolSession::new(two_stock_setup(), 65).unwrap();
    let first = session.step_frame().unwrap();
    for _ in 1..session.state.game.state.setup.ticks_per_day {
        session.step_frame().unwrap();
    }
    session.end_civil_day_update().unwrap();
    let save = session.save().unwrap();
    let mut restored = super::ProtocolSession::restore(&save).unwrap();
    let second = restored.step_frame().unwrap();
    second.validate().unwrap();
    assert!(restored.seq() > first.seq_to);

    let wire = serde_json::to_value(&second).unwrap();
    let parsed: crate::session::protocol::TickFrame = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(parsed.facts.len(), second.facts.len());
    for (left, right) in parsed.facts.iter().zip(second.facts.iter()) {
        assert_eq!(&left.key, &right.key);
        assert_eq!(
            left.event, right.event,
            "wire 往返必须保留完整事件字段而非只有 seq"
        );
    }
    let mut obsolete = wire.clone();
    obsolete["events"] = serde_json::json!([]);
    assert!(serde_json::from_value::<crate::session::protocol::TickFrame>(obsolete).is_err());
    let mut obsolete = wire;
    obsolete["facts"][0]["canonical_payload"] = serde_json::json!("{}");
    assert!(serde_json::from_value::<crate::session::protocol::TickFrame>(obsolete).is_err());
}

#[test]
fn real_trade_fact_retains_both_receipt_legs_and_t1_delivery() {
    use crate::session::pipeline::ReceiptKind;
    use crate::{AccountId, AccountKind, Intent, LimitPrice, Money, Side};
    let mut setup = two_stock_setup();
    setup.stocks[0].float_shares = 1_000;
    let mut game = GameSession::new(setup, 67).unwrap();
    let code = game.stock_id("600101").unwrap();
    let seller = game
        .state
        .accounts
        .iter()
        .find(|(_, account)| {
            account.kind() != AccountKind::Player
                && account
                    .position(&code)
                    .is_some_and(|position| position.qty() >= 100)
        })
        .map(|(id, _)| *id)
        .expect("真实开局必须给至少一个 NPC 分配可卖股份");
    let received = game
        .state
        .ingress_receipt_cursors
        .receive(
            seller,
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1_000)),
                qty: 100,
            },
        )
        .unwrap();
    crate::session::pipeline::staged_decision::stage(
        crate::session::pipeline::NpcDecisionHandover::new(
            game.tick(),
            vec![seller],
            vec![received],
            Vec::new(),
        ),
    );
    game.enqueue_player_intent(
        AccountId(0),
        Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1_000)),
            qty: 100,
        },
    )
    .unwrap();
    let mut protocol = super::ProtocolSession::from_game(game, None);
    let (frame, evidence) = protocol.step_frame_with_commit_evidence().unwrap();
    frame.validate().unwrap();
    let trades = frame
        .facts
        .iter()
        .filter(|fact| matches!(fact.event, Event::Trade { .. }))
        .collect::<Vec<_>>();
    let [trade] = trades.as_slice() else {
        panic!("真实成交必须恰好产生一条 Trade 事实：{trades:?}")
    };
    let Event::Trade {
        code: traded,
        price,
        qty,
        maker,
        taker,
        ..
    } = &trade.event
    else {
        unreachable!()
    };
    assert_eq!(
        (*traded, *price, *qty),
        (code, Money::from_cents(1_000), 100)
    );
    assert_eq!(
        std::collections::BTreeSet::from([*maker, *taker]),
        std::collections::BTreeSet::from([AccountId(0), seller])
    );
    let fills = evidence
        .receipts()
        .iter()
        .filter(|receipt| receipt.kind == ReceiptKind::Fill)
        .collect::<Vec<_>>();
    assert_eq!(
        fills.len(),
        2,
        "每条 Trade 保留真实买卖两个 Fill receipt，不重造身份"
    );
    for receipt in &fills {
        assert_eq!(receipt.envelope.stock, code);
        assert_eq!(receipt.qty_before - receipt.qty_after, *qty);
        assert_eq!(
            receipt.value_after.cents() - receipt.value_before.cents(),
            100_000
        );
        assert_eq!(receipt.local_key.transition_envelope(), &receipt.envelope);
    }
    assert_eq!(
        std::collections::BTreeSet::from([fills[0].envelope.account, fills[1].envelope.account]),
        std::collections::BTreeSet::from([*maker, *taker])
    );
    assert_eq!(
        protocol.game().snapshot().accounts[&AccountId(0)].positions[&code].t1_locked,
        100
    );
}

#[test]
fn prepared_projection_shares_runtime_account_and_order_storage() {
    let game = GameSession::new(two_stock_setup(), 69).unwrap();
    let mut snapshot = game.runtime_snapshot();
    let runtime =
        GameSession::public_runtime_from_prepared(&mut snapshot, game.player_working_orders())
            .unwrap();
    let mut prepared = crate::session::protocol::commit::PreparedTickProjection {
        snapshot,
        runtime,
        etf_iopv: None,
        etf_issued_shares: None,
    };
    let seq_from = prepared.snapshot.seq;
    let (_, projected) = crate::session::protocol::commit::TickCandidateProjection::from_prepared(
        &mut prepared,
        seq_from,
    )
    .project_frame_and_runtime(Vec::new())
    .unwrap();
    assert!(
        projected.test_shares_storage_with(&prepared.runtime),
        "Prepared 投影必须共享账户与玩家订单存储"
    );
    assert!(prepared.snapshot.markets.is_empty());
    assert!(prepared.snapshot.active_daily_candles.is_empty());
}

#[test]
fn prepared_projection_moves_maps_and_preserves_clone_path_parity() {
    use crate::session::protocol::{TickCandidateProjection, TickFrame};

    let mut game = GameSession::new(two_stock_setup(), 70).unwrap();
    let frame = game.step_frame().unwrap();
    frame.validate().unwrap();
    let mut snapshot = game.runtime_snapshot();
    snapshot.tick = frame.tick;
    snapshot.seq = frame.seq_to;
    snapshot.phase = game.phase();
    snapshot.mirror_origin = game.runtime_mirror_origin();
    let expected = TickFrame {
        facts: frame.facts.clone(),
        tick: frame.tick,
        timeseries_payload: crate::session::protocol::project_timeseries(
            &frame.facts,
            snapshot.clone(),
        ),
        seq_from: frame.seq_from,
        seq_to: frame.seq_to,
    };
    let runtime =
        GameSession::public_runtime_from_prepared(&mut snapshot, game.player_working_orders())
            .unwrap();
    let expected_runtime = runtime.clone();
    let metadata = (
        snapshot.tick,
        snapshot.seq,
        snapshot.phase,
        snapshot.mirror_origin,
    );
    let mut prepared = crate::session::protocol::commit::PreparedTickProjection {
        snapshot,
        runtime,
        etf_iopv: None,
        etf_issued_shares: None,
    };
    let (actual, projected_runtime) =
        TickCandidateProjection::from_prepared(&mut prepared, frame.seq_from)
            .project_frame_and_runtime(frame.facts.clone())
            .unwrap();

    assert_eq!(actual, expected, "移动后必须逐字段保持旧 clone 路径结果");
    assert_eq!(
        serde_json::to_value(&actual).unwrap(),
        serde_json::to_value(&expected).unwrap(),
        "移动后必须保持 TickFrame serde 输出"
    );
    assert_eq!(
        projected_runtime.test_projection(),
        expected_runtime.test_projection(),
        "移动后 runtime 字段与 serde 投影必须保持不变"
    );
    assert!(projected_runtime.test_shares_storage_with(&prepared.runtime));
    assert!(prepared.snapshot.markets.is_empty());
    assert!(prepared.snapshot.active_daily_candles.is_empty());
    assert_eq!(
        (
            prepared.snapshot.tick,
            prepared.snapshot.seq,
            prepared.snapshot.phase,
            prepared.snapshot.mirror_origin,
        ),
        metadata,
        "移动两个 map 后安装校验元数据必须保持可读"
    );
}

#[test]
fn civil_publication_moves_history_without_cloning_for_the_delivery_boundary() {
    use crate::session::protocol::take_frame_clones_for_test;
    let setup = two_stock_setup();
    let frame_count = setup.ticks_per_day as usize;
    let mut session = super::ProtocolSession::new(setup, 68).unwrap();
    let mut first_facts = None;
    for index in 0..frame_count {
        session.step_frame().unwrap();
        if index == 0 {
            first_facts = Some(session.state.intraday.last().unwrap().facts.as_ptr() as usize);
        }
    }
    let owner = first_facts.unwrap();
    take_frame_clones_for_test();
    let update = session.end_civil_day_update().unwrap();
    assert_eq!(update.refresh.intraday.len(), frame_count);
    assert_eq!(
        take_frame_clones_for_test(),
        (0, 0),
        "日结必须移动唯一 history chunk"
    );
    assert_eq!(update.refresh.intraday[0].facts.as_ptr() as usize, owner);
    update.validate().unwrap();
    assert_eq!(take_frame_clones_for_test(), (0, 0));
}

#[test]
fn civil_publication_checkpoint_fallback_clones_only_shared_prefix() {
    use crate::session::protocol::take_frame_clones_for_test;
    let mut setup = two_stock_setup();
    setup.ticks_per_day = 8;
    let mut session = super::ProtocolSession::new(setup, 68).unwrap();
    let mut prefix_facts = 0;
    for _ in 0..5 {
        prefix_facts += session.step_frame().unwrap().facts.len();
    }
    let checkpoint = session.checkpoint().unwrap();
    let prefix: Vec<_> = checkpoint
        .state
        .intraday
        .iter()
        .map(|frame| frame.facts.as_ptr())
        .collect();
    let mut suffix = Vec::new();
    for _ in 0..3 {
        session.step_frame().unwrap();
        suffix.push(session.state.intraday.last().unwrap().facts.as_ptr() as usize);
    }
    take_frame_clones_for_test();
    let update = session.end_civil_day_update().unwrap();
    assert_eq!(take_frame_clones_for_test(), (5, prefix_facts));
    for (index, pointer) in prefix.into_iter().enumerate() {
        assert_ne!(update.refresh.intraday[index].facts.as_ptr(), pointer);
        assert_eq!(
            checkpoint
                .state
                .intraday
                .iter()
                .nth(index)
                .unwrap()
                .facts
                .as_ptr(),
            pointer
        );
    }
    for (index, pointer) in suffix.into_iter().enumerate() {
        assert_eq!(
            update.refresh.intraday[index + 5].facts.as_ptr() as usize,
            pointer
        );
    }
}

#[test]
fn civil_publication_empty_history_after_checkpoint_does_not_clone() {
    use crate::session::protocol::take_frame_clones_for_test;
    let mut setup = two_stock_setup();
    setup.start_date = crate::CivilDate::from_iso("2030-01-05").unwrap();
    let mut session = super::ProtocolSession::new(setup, 68).unwrap();
    session.checkpoint().unwrap();
    take_frame_clones_for_test();
    let update = session.end_civil_day_update().unwrap();
    assert!(update.refresh.intraday.is_empty());
    assert_eq!(take_frame_clones_for_test(), (0, 0));
}

#[test]
fn civil_publication_rejects_empty_after_close_history_without_cloning() {
    use crate::session::protocol::take_frame_clones_for_test;
    let mut session = super::ProtocolSession::new(two_stock_setup(), 68).unwrap();
    session.checkpoint().unwrap();
    take_frame_clones_for_test();
    assert!(session.end_civil_day_update().is_err());
    assert_eq!(take_frame_clones_for_test(), (0, 0));
    assert!(session.state.intraday.is_empty());
}

#[test]
fn civil_update_rejects_non_after_close_with_nonempty_history() {
    let mut setup = two_stock_setup();
    setup.start_date = crate::CivilDate::from_iso("2030-01-05").unwrap();
    let mut session = super::ProtocolSession::new(setup, 68).unwrap();
    let mut update = session.end_civil_day_update().unwrap();
    update
        .refresh
        .intraday
        .push(crate::session::protocol::TickFrame {
            tick: 1,
            facts: Vec::new(),
            timeseries_payload: Default::default(),
            seq_from: 0,
            seq_to: 0,
        });
    assert!(update.validate().is_err());
}

#[test]
fn projection_moves_the_same_record_batch_and_rejected_callback_installs_nothing() {
    #[cfg(all(test, libos_native))]
    if crate::runtime::step_runtime_enabled() {
        // 原 serial 候选可重试合同完整保留；父 case 继续核对 native 的首错终态。
        super::ProtocolSession::run_serial_checkpoint_probe_for_test();
    }
    let mut game = GameSession::new(two_stock_setup(), 66).unwrap();
    #[cfg(all(test, libos_native))]
    let native_before = if crate::runtime::step_runtime_enabled() {
        game.construct_runtime_driver_lazy_for_test().unwrap();
        Some(game.save().unwrap())
    } else {
        None
    };
    let before = game.business_state_hash().unwrap();
    let fatal = StepFatal::InvariantViolation {
        location: "single_owner_tests::precommit".into(),
        description: "拒绝已构造但未提交的 publication".into(),
    };
    let mut projected = 0;
    let failure = game.step_frame_and_commit(false, |mut projection, facts| {
        assert!(!facts.is_empty());
        let owner = facts.as_ptr();
        let frame = projection.project_frame(facts)?;
        assert_eq!(
            owner,
            frame.facts.as_ptr(),
            "candidate→frame 必须移动同一记录批次而非重建 event/key"
        );
        frame.validate().unwrap();
        projected += frame.facts.len();
        Err::<(), _>(fatal.clone())
    });
    assert_eq!(failure.unwrap_err(), fatal);
    assert!(
        projected > 0,
        "必须真实执行到 candidate publication callback"
    );
    assert_eq!(game.business_state_hash().unwrap(), before);
    #[cfg(all(test, libos_native))]
    if let Some(saved) = native_before {
        assert_eq!(game.poison_reason(), Some(&fatal));
        assert_eq!(
            serde_json::to_value(game.save_projection(saved.runtime_state.clone())).unwrap(),
            serde_json::to_value(saved).unwrap(),
            "native callback 拒绝不得安装任何 candidate 事实"
        );
        assert!(
            matches!(game.save(), Err(crate::SessionError::Step(ref actual)) if actual == &fatal)
        );
        let mut session = super::ProtocolSession::from_game(game, None);
        assert_eq!(session.step_frame().unwrap_err(), fatal);
        assert!(
            matches!(session.end_civil_day_update(), Err(crate::SessionError::Step(ref actual)) if actual == &fatal)
        );
        return;
    }
    assert!(game.poison_reason().is_none());
    let mut session = super::ProtocolSession::from_game(game, None);
    let frame = session.step_frame().unwrap();
    assert_eq!(frame.tick, 1);
    frame.validate().unwrap();
}
