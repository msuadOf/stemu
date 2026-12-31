use super::super::*;
use super::saved_runtime::*;
use crate::session::pipeline::{
    transition::{FillTransition, SellFillInput},
    Envelope, EnvelopeAudit, EnvelopeKey, EnvelopeLedger, FeeComponents, JournalRank,
    ReceiptLocalKey, ReceiptSource, ReceiptTransition,
};

fn session_with_runtime_state() -> GameSession {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.simulation_policy_id = SIMULATION_POLICY_ID.to_owned();
    GameSession::new(setup, 42).expect("runtime_state fixture 必须有效")
}

fn desk_mirror_session() -> (GameSession, StockId, SavedRuntimeState) {
    let mut session = session_with_runtime_state();
    let code = StockId(0);
    session.state.setup.closing_auction_ticks = 1;
    session.state.tick = 99;
    assert_eq!(session.phase(), TradingPhase::ClosingAuction);
    session
        .state
        .markets
        .get_mut(&code)
        .unwrap()
        .restore_resting_orders(&[], 360)
        .unwrap();
    let mut state = capture_runtime_state(&session).unwrap();
    state.book_public_cutoff_sequences.insert(code, 792);
    session.state.desk_book_mirror.insert(
        code,
        std::sync::Arc::new(DeskBookMirror {
            orders: Vec::new(),
            next_serial: 792,
            public_cutoff_serial: 792,
            last_price: session.state.markets[&code].last_price(),
        }),
    );
    (session, code, state)
}

#[test]
fn runtime_cutoff_uses_desk_serial_instead_of_legacy_book_cursor() {
    let (session, code, state) = desk_mirror_session();

    validate_runtime_state(&session, &state).expect("desk cutoff 792 不得超过旧簿 cursor 360");
    assert_eq!(state.book_public_cutoff_sequences[&code], 792);
    assert_eq!(session.state.markets[&code].book_next_sequence(), 360);
}

#[test]
fn runtime_cutoff_above_desk_serial_reports_fault2291_with_desk_cursor() {
    let (session, code, mut state) = desk_mirror_session();
    state.book_public_cutoff_sequences.insert(code, 793);

    let error = validate_runtime_state(&session, &state).unwrap_err();
    assert!(matches!(error, SessionError::InvalidSave(fault)
        if fault.code == 2291 && fault.context == vec![u64::from(code.0), 793, 792]));
}

#[test]
fn runtime_cutoff_nonzero_remains_invalid_in_continuous_and_preopen() {
    for (auction_ticks, tick, expected_phase) in [
        (0, 0, TradingPhase::Continuous),
        (3, 2, TradingPhase::PreOpen),
    ] {
        let mut session = session_with_runtime_state();
        session.state.setup.auction_ticks = auction_ticks;
        let code = StockId(0);
        session.state.tick = 99;
        session
            .state
            .markets
            .get_mut(&code)
            .unwrap()
            .restore_resting_orders(&[], 360)
            .unwrap();
        let mut state = capture_runtime_state(&session).unwrap();
        state.book_public_cutoff_sequences.insert(code, 792);
        session.state.desk_book_mirror.insert(
            code,
            std::sync::Arc::new(DeskBookMirror {
                orders: Vec::new(),
                next_serial: 792,
                public_cutoff_serial: 792,
                last_price: session.state.markets[&code].last_price(),
            }),
        );
        state.book_public_cutoff_sequences.insert(code, 1);
        session.state.tick = tick;
        assert_eq!(session.phase(), expected_phase);

        let error = validate_runtime_state(&session, &state).unwrap_err();
        assert!(matches!(error, SessionError::InvalidSave(fault)
            if fault.code == 2291 && fault.context == vec![u64::from(code.0), 1, 792]));
    }
}

#[test]
fn restored_second_day_desk_serial_survives_day_end_save_candidate() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 0;
    setup.closing_auction_ticks = 1;
    let mut session = GameSession::new(setup, 42).unwrap();
    let code = StockId(0);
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
    for _ in 0..session.state.setup.ticks_per_day {
        session.step().unwrap();
    }
    let first_day = session.save().unwrap();
    let first_serial = first_day.book_next_sequences[&code];
    let mut restored = GameSession::restore(&first_day).unwrap();
    restored.end_civil_day().unwrap();
    restored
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
    restored.step().unwrap();
    assert!(restored.state.desk_book_mirror[&code].next_serial > first_serial);
    for _ in 1..restored.state.setup.ticks_per_day - 1 {
        restored.step().unwrap();
    }
    assert_eq!(restored.phase(), TradingPhase::ClosingAuction);
    let second_day = restored
        .save()
        .expect("第二日日结候选必须使用 desk 有效游标校验");
    assert!(second_day.book_next_sequences[&code] > first_serial);
    let cutoff = second_day.runtime_state.book_public_cutoff_sequences[&code];
    assert!(
        cutoff > first_serial,
        "第二日日结候选必须保留非零 desk 截点"
    );
    assert!(restored.state.markets[&code].book_next_sequence() < cutoff);
    assert!(cutoff <= second_day.book_next_sequences[&code]);
}

#[test]
fn restore_keeps_cognitive_profiles_independent_from_execution_styles() {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 1;
    let mut session = GameSession::new(setup, 42).expect("mixed NPC fixture must initialize");
    let retail = AccountId(1);
    let institution = AccountId(2);

    let retail_execution = session.state.accounts[&retail]
        .strategy()
        .expect("retail execution strategy exists")
        .profile();
    let retail_cognition = match retail_execution {
        crate::strategy::StrategyProfile::Retail(crate::strategy::RetailStyle::LongTerm) => {
            crate::strategy::RetailStyle::Noise
        }
        _ => crate::strategy::RetailStyle::LongTerm,
    };
    let retail_cognition = crate::strategy::StrategyProfile::Retail(retail_cognition);
    let mut retail_rng = crate::session::SplitMix64::new(1201);
    let retail_analysis =
        crate::strategy::derive_analysis_profile(&retail_cognition, retail, &mut retail_rng)
            .expect("retail cognition profile must derive");
    *session
        .state
        .belief_participants
        .get_mut(&retail)
        .expect("retail participant exists")
        .belief_mut() = crate::strategy::BeliefBook::new(
        retail,
        retail_cognition.clone(),
        retail_analysis,
        &mut retail_rng,
    );

    assert_eq!(
        session.state.accounts[&institution]
            .strategy()
            .expect("institution execution strategy exists")
            .institution_style(),
        Some(crate::strategy::InstitutionStyle::DeepValue)
    );
    let institution_cognition =
        crate::strategy::StrategyProfile::Institution(crate::strategy::InstitutionStyle::Growth);
    let mut institution_rng = crate::session::SplitMix64::new(1202);
    let institution_analysis = crate::strategy::derive_analysis_profile(
        &institution_cognition,
        institution,
        &mut institution_rng,
    )
    .expect("institution cognition profile must derive");
    *session
        .state
        .belief_participants
        .get_mut(&institution)
        .expect("institution participant exists")
        .belief_mut() = crate::strategy::BeliefBook::new(
        institution,
        institution_cognition.clone(),
        institution_analysis,
        &mut institution_rng,
    );

    let mut restored = GameSession::restore(&session.save().expect("separated profiles save"))
        .expect("cognition and execution styles may differ within account kind");
    assert_eq!(
        restored.state.belief_participants[&institution]
            .belief()
            .profile(),
        &institution_cognition
    );
    assert_eq!(
        restored.state.accounts[&institution]
            .strategy()
            .unwrap()
            .profile(),
        crate::strategy::StrategyProfile::Institution(crate::strategy::InstitutionStyle::DeepValue)
    );
    assert_eq!(
        restored.state.belief_participants[&retail]
            .belief()
            .profile(),
        &retail_cognition
    );
    assert!(restored.state.belief_participants[&retail]
        .belief()
        .analysis()
        .fundamental_method()
        .is_some());
    let market = restored.build_market_view();
    let code = *market.stocks.keys().next().unwrap();
    let assessments = restored
        .capture_retail_analysis(&[retail], &market)
        .expect("explicit retail analysis must consume its cognition profile");
    assert!(assessments[&retail].contains_key(&code));
    restored
        .step()
        .expect("separated profiles must support a tick");

    let resaved = restored.save().expect("separated profiles resave");
    let rebuilt = GameSession::restore(&resaved).expect("resaved profiles restore");
    assert_eq!(
        rebuilt.state.belief_participants[&institution]
            .belief()
            .profile(),
        &institution_cognition
    );
    assert_eq!(
        resaved.runtime_state.strategy_states[&institution].profile(),
        crate::strategy::StrategyProfile::Institution(crate::strategy::InstitutionStyle::DeepValue)
    );
    assert_eq!(
        rebuilt.state.belief_participants[&retail]
            .belief()
            .profile(),
        &retail_cognition
    );

    let mut wrong_owner = serde_json::to_value(&resaved).expect("save serializes");
    let institution_key = institution.0.to_string();
    wrong_owner["belief_books"][institution_key]["npc"] = serde_json::json!(retail.0.to_string());
    let wrong_owner: SaveSlot = serde_json::from_value(wrong_owner).expect("typed edited save");
    // 数值断言替代原文本断言 "belief book owner"（fault2124：信念账 owner 与键不一致）。
    assert!(matches!(
        GameSession::restore(&wrong_owner),
        Err(SessionError::InvalidSave(fault)) if fault.code == 2124
    ));

    let mut wrong_kind = serde_json::to_value(&resaved).expect("save serializes");
    wrong_kind["belief_books"][institution.0.to_string()]["profile"] = serde_json::to_value(
        crate::strategy::StrategyProfile::Retail(crate::strategy::RetailStyle::LongTerm),
    )
    .expect("retail profile serializes");
    let wrong_kind: SaveSlot = serde_json::from_value(wrong_kind).expect("typed edited save");
    // 数值断言替代原文本断言 "belief profile conflicts with account kind"
    // （fault2125：信念画像与账户类别冲突）。
    assert!(matches!(
        GameSession::restore(&wrong_kind),
        Err(SessionError::InvalidSave(fault)) if fault.code == 2125
    ));
}

fn saved_fee_components(fees: FeeComponents) -> SavedFeeComponents {
    SavedFeeComponents {
        commission: fees.commission,
        stamp_tax: fees.stamp_tax,
        transfer_fee: fees.transfer_fee,
    }
}

#[test]
fn restore_rejects_plan_child_that_does_not_match_a_live_order() {
    let mut session = session_with_runtime_state();
    let code = StockId(0);
    let institution = AccountId(1);
    let mut events = Vec::new();
    session.seed_order_for_test(
        AccountId(0),
        Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1_000)),
            qty: 100,
        },
        &mut events,
    );
    let player_order = events
        .iter()
        .find_map(|event| match event {
            Event::OrderAccepted { id, .. } => Some(*id),
            _ => None,
        })
        .expect("fixture player order must be accepted");
    let plan_id = session
        .state
        .plans
        .create(crate::plans::PlanOpen {
            account: institution,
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
        .unwrap();
    session
        .state
        .plans
        .install_execution(plan_id, 100, Money::from_cents(1_000), 480)
        .unwrap();
    let mut forged = session
        .save()
        .expect("an execution leg without a child is valid");
    {
        let mut encoded = serde_json::to_value(&forged).unwrap();
        let plan_index = encoded["plans"]["plans"]
            .as_array()
            .unwrap()
            .iter()
            .position(|plan| plan["Investor"]["plan_id"] == serde_json::to_value(plan_id).unwrap())
            .unwrap();
        encoded["plans"]["plans"][plan_index]["Investor"]["active_child_order_id"] =
            serde_json::json!(player_order.0);
        forged = serde_json::from_value(encoded).unwrap();
    }

    // 数值断言替代原文本断言 "active child does not match a live order"
    // （fault1042：计划在途子委托无法唯一重建）。
    assert!(matches!(
        GameSession::restore(&forged),
        Err(SessionError::InvalidSave(fault)) if fault.code == 1042
            && fault.context == plan_id.error_context_with([u64::from(code.0)])
    ));
}

fn low_price_session() -> GameSession {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.stocks[0].initial_price = Money::from_cents(1);
    setup.config.commission_min = Money::ZERO;
    setup.simulation_policy_id = SIMULATION_POLICY_ID.to_owned();
    GameSession::new(setup, 42).expect("low-price runtime_state fixture 必须有效")
}

fn gross_capped_fee_session() -> GameSession {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.stocks[0].initial_price = Money::from_cents(1);
    setup.simulation_policy_id = SIMULATION_POLICY_ID.to_owned();
    GameSession::new(setup, 42).expect("gross-capped runtime_state fixture 必须有效")
}

fn install_live_buy(session: &mut GameSession) -> EnvelopeKey {
    let code = StockId(0);
    let key = EnvelopeKey {
        account: AccountId(1),
        stock: code,
        order: OrderId(1),
        side: Side::Buy,
    };
    let result = session
        .state
        .markets
        .get_mut(&code)
        .expect("fixture market must exist")
        .place(Order {
            id: key.order,
            side: key.side,
            price: Money::from_cents(1_000),
            qty: 100,
            original_qty: 100,
            filled_qty: 0,
            filled_value: Money::ZERO,
            owner: key.account,
            seq: 1,
        })
        .expect("fixture order must be accepted");
    assert!(result.trades.is_empty());
    assert!(result.resting.is_some());
    session.state.next_order_id = 2;
    session
        .hydrate_or_validate_envelope_ledger()
        .expect("fixture ledger must hydrate");
    key
}

fn install_receipt_prefix(session: &mut GameSession, envelope: EnvelopeKey) {
    let local_key = ReceiptLocalKey::new(
        JournalRank::SealedBatch,
        ReceiptSource::SealedIntent(0),
        ReceiptTransition {
            envelope,
            ordinal: 0,
        },
    )
    .expect("fixture receipt identity must be valid");
    session
        .state
        .retail_projection_seen
        .insert_test_identity(0, local_key);
    session.state.next_receipt_base = 1;
    session.state.envelope_ledger = EnvelopeLedger::new(
        session.state.next_receipt_base,
        session
            .project_live_envelopes()
            .expect("fixture live envelope projection must succeed"),
    )
    .expect("fixture ledger cursor must be valid");
}

fn install_partially_filled_sell(session: &mut GameSession) -> EnvelopeKey {
    let code = StockId(0);
    let key = EnvelopeKey {
        account: AccountId(1),
        stock: code,
        order: OrderId(1),
        side: Side::Sell,
    };
    let filled_value = Money::from_cents(50_001);
    session
        .fixture_account_mut(&key.account)
        .expect("fixture seller must exist")
        .grant_position(code, 1, Money::from_cents(1))
        .expect("fixture historical holding must be valid");
    let result = session
        .state
        .markets
        .get_mut(&code)
        .expect("fixture market must exist")
        .place(Order {
            id: key.order,
            side: key.side,
            price: Money::from_cents(1),
            qty: 1,
            original_qty: 50_002,
            filled_qty: 50_001,
            filled_value,
            owner: key.account,
            seq: 1,
        })
        .expect("fixture partially-filled order must rest");
    assert!(result.trades.is_empty());
    assert!(result.resting.is_some());
    session.state.next_order_id = 2;
    let nominal = FeeComponents {
        commission: session.state.setup.config.commission(filled_value).unwrap(),
        stamp_tax: session.state.setup.config.stamp_tax(filled_value).unwrap(),
        transfer_fee: session
            .state
            .setup
            .config
            .transfer_fee(filled_value)
            .unwrap(),
    };
    let charged = FeeComponents {
        commission: Money::from_cents(13),
        stamp_tax: Money::from_cents(25),
        transfer_fee: Money::ZERO,
    };
    session.state.envelope_ledger = EnvelopeLedger::new(
        0,
        [Envelope::tick_start_existing(
            key.clone(),
            Money::ZERO,
            1,
            EnvelopeAudit {
                limit: Money::from_cents(1),
                remaining_qty: 1,
                filled_qty: 50_001,
                filled_value,
                nominal,
                charged,
            },
        )],
    )
    .expect("fixture cumulative fee ledger must be valid");
    key
}

fn install_gross_capped_sell(session: &mut GameSession) -> EnvelopeKey {
    let code = StockId(0);
    let key = EnvelopeKey {
        account: AccountId(1),
        stock: code,
        order: OrderId(1),
        side: Side::Sell,
    };
    let filled_value = Money::from_cents(100);
    session
        .fixture_account_mut(&key.account)
        .expect("fixture seller must exist")
        .grant_position(code, 1, Money::from_cents(1))
        .expect("fixture historical holding must be valid");
    let result = session
        .state
        .markets
        .get_mut(&code)
        .expect("fixture market must exist")
        .place(Order {
            id: key.order,
            side: key.side,
            price: Money::from_cents(1),
            qty: 1,
            original_qty: 101,
            filled_qty: 100,
            filled_value,
            owner: key.account,
            seq: 1,
        })
        .expect("fixture partially-filled order must rest");
    assert!(result.trades.is_empty());
    assert!(result.resting.is_some());
    session.state.next_order_id = 2;
    let nominal = FeeComponents {
        commission: session.state.setup.config.commission(filled_value).unwrap(),
        stamp_tax: session.state.setup.config.stamp_tax(filled_value).unwrap(),
        transfer_fee: session
            .state
            .setup
            .config
            .transfer_fee(filled_value)
            .unwrap(),
    };
    assert!(nominal.commission > filled_value);
    session.state.envelope_ledger = EnvelopeLedger::new(
        0,
        [Envelope::tick_start_existing(
            key.clone(),
            Money::ZERO,
            1,
            EnvelopeAudit {
                limit: Money::from_cents(1),
                remaining_qty: 1,
                filled_qty: 100,
                filled_value,
                nominal,
                charged: FeeComponents {
                    commission: filled_value,
                    stamp_tax: Money::ZERO,
                    transfer_fee: Money::ZERO,
                },
            },
        )],
    )
    .expect("fixture capped-fee ledger must be valid");
    key
}

fn install_unfilled_gross_capped_sell(session: &mut GameSession) -> EnvelopeKey {
    let code = StockId(0);
    let key = EnvelopeKey {
        account: AccountId(1),
        stock: code,
        order: OrderId(1),
        side: Side::Sell,
    };
    session
        .fixture_account_mut(&key.account)
        .expect("fixture seller must exist")
        .grant_position(code, 2, Money::from_cents(1))
        .expect("fixture historical holding must be valid");
    let result = session
        .state
        .markets
        .get_mut(&code)
        .expect("fixture market must exist")
        .place(Order {
            id: key.order,
            side: key.side,
            price: Money::from_cents(1),
            qty: 2,
            original_qty: 2,
            filled_qty: 0,
            filled_value: Money::ZERO,
            owner: key.account,
            seq: 1,
        })
        .expect("fixture sell must rest");
    assert!(result.trades.is_empty());
    assert!(result.resting.is_some());
    session.state.next_order_id = 2;
    session
        .hydrate_or_validate_envelope_ledger()
        .expect("fixture ledger must hydrate");
    key
}

/// 断言解压/解码层拒绝为指定数字错误码（数值断言替代原文本 contains 助手）。
fn assert_invalid_save(error: SessionError, code: u16) {
    match error {
        SessionError::InvalidSave(fault) => {
            assert!(fault.code == code, "expected fault {code} in {fault:?}")
        }
        other => panic!("corrupt persisted input must be InvalidSave, got {other}"),
    }
}

fn restore_error(save: &SaveSlot) -> SessionError {
    match GameSession::restore(save) {
        Ok(_) => panic!("corrupt save must be rejected"),
        Err(error) => error,
    }
}

#[test]
fn save_decoder_accepts_current_structure_and_rejects_version_markers() {
    let session = session_with_runtime_state();
    let mut value = serde_json::to_value(session.save().unwrap()).unwrap();
    value.as_object_mut().unwrap().remove("schema_version");
    let json = serde_json::to_vec(&value).unwrap();
    decode_save_slot(&json, &SaveDecodeLimits::default()).unwrap();
    for marker in [
        serde_json::json!(1),
        serde_json::json!(2),
        serde_json::json!(3),
        serde_json::json!(4),
        serde_json::Value::Null,
        serde_json::json!("3"),
    ] {
        value
            .as_object_mut()
            .unwrap()
            .insert("schema_version".to_owned(), marker);
        let json = serde_json::to_vec(&value).unwrap();
        // 数值断言替代原文本断言 "schema_version"
        // （fault2080：存档 JSON 不可解码，schema_version 版本标记被严格结构拒绝）。
        assert_invalid_save(
            decode_save_slot(&json, &SaveDecodeLimits::default()).unwrap_err(),
            2080,
        );
    }
}

#[test]
fn new_session_rejects_legacy_and_unknown_simulation_policies() {
    for policy in [
        "a-share-simulation-v1",
        "a-share-simulation-v2",
        "a-share-simulation-unknown",
    ] {
        let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
        setup.simulation_policy_id = policy.to_owned();
        let error = match GameSession::new(setup, 42) {
            Ok(_) => panic!("new session must reject unsupported policy {policy:?}"),
            Err(error) => error,
        };
        match error {
            // 数值断言替代原文本断言 contains(SIMULATION_POLICY_ID)
            // （fault1006：模拟政策身份不匹配；期望/实际政策 id 槽位待 C 批数值化）。
            SessionError::InvalidSetup(fault) => assert!(
                fault.code == 1006,
                "policy rejection must be the simulation policy identity fault: {fault:?}"
            ),
            other => panic!("unsupported policy must be InvalidSetup, got {other}"),
        }
    }
}

#[test]
fn fresh_session_strategy_and_attention_share_exact_canonical_probability() {
    let session = GameSession::new(super::super::npc_working_quote_tests::quote_setup(0), 994)
        .expect("runtime_state session 必须有效");
    let state = capture_runtime_state(&session).expect("新局 runtime_state 权威状态必须一致");
    for (account, strategy) in state.strategy_states {
        assert_eq!(
            strategy.base_observation_probability().to_bits(),
            session.state.npc_attention[&account]
                .base_probability
                .to_bits(),
        );
    }
}

#[test]
fn healthy_initial_quiet_point_roundtrips_complete_strategy_state() {
    let source = session_with_runtime_state();
    let state = capture_runtime_state(&source).expect("healthy quiet point must capture");

    assert!(!state.poisoned);
    assert_eq!(state.next_receipt_base, 0);
    assert!(state.live_envelopes.is_empty());
    assert!(state.retail_projection_seen.is_empty());
    assert_eq!(state.strategy_states.len(), 1);

    let mut restored = session_with_runtime_state();
    restore_runtime_state(&mut restored, &state).expect("有效 runtime_state 必须可恢复");
    assert_eq!(capture_runtime_state(&restored).unwrap(), state);
}

#[test]
fn live_envelope_and_receipt_prefix_roundtrip_losslessly() {
    let mut source = session_with_runtime_state();
    let envelope = install_live_buy(&mut source);
    install_receipt_prefix(&mut source, envelope);
    let state = capture_runtime_state(&source).expect("non-empty quiet point must capture");

    assert_eq!(state.live_envelopes.len(), 1);
    assert_eq!(state.retail_projection_seen.len(), 1);
    assert_eq!(state.retail_projection_seen[0].index, 0);
    assert_eq!(state.next_receipt_base, 1);

    let mut restored = session_with_runtime_state();
    install_live_buy(&mut restored);
    restore_runtime_state(&mut restored, &state).expect("非空 runtime_state 必须可恢复");
    assert_eq!(restored.state.next_receipt_base, 1);
    assert_eq!(restored.state.envelope_ledger.next_receipt_index(), 1);
    assert_eq!(capture_runtime_state(&restored).unwrap(), state);
}

#[test]
fn save_omits_snapshot_and_envelope_mirrors_but_keeps_charged_fees() {
    let mut source = low_price_session();
    install_partially_filled_sell(&mut source);
    let save = source.save().expect("path-dependent fee history must save");
    let encoded = serde_json::to_value(&save).expect("save must encode");
    let snapshot = encoded["snapshot"].as_object().unwrap();
    assert!(!snapshot.contains_key("day"));
    assert!(!snapshot.contains_key("phase"));
    let envelope = encoded["runtime_state"]["live_envelopes"][0]
        .as_object()
        .unwrap();
    // D5 restore 链最后一层：remaining/filled/limit/purse 自"派生镜像"
    // 升格为一等数值面（runtime 形态 desk 权威不在 restore 侧——旧簿
    // 空时它们是唯一载体，remaining 退占位使续拍种子量错）。live 资源
    // 与 nominal 仍是派生面不入档（restore 重建：live= purse/remaining
    // 组装、nominal=费用表重算）。
    assert_eq!(
        envelope.keys().cloned().collect::<Vec<_>>(),
        [
            "charged",
            "filled_qty",
            "filled_value",
            "key",
            "limit",
            "purse",
            "remaining_qty"
        ]
    );
    assert_eq!(
        envelope["charged"]["commission"],
        serde_json::json!(source
            .state
            .setup
            .config
            .commission(Money::from_cents(50_001))
            .unwrap())
    );
    let restored = GameSession::restore(&save).expect("tick/setup must reconstruct time state");
    assert_eq!(restored.day(), source.day());
    assert_eq!(restored.phase(), source.phase());
}

#[test]
fn execution_leg_wire_rejects_injected_unknown_fields() {
    let leg = crate::plans::PlanExecutionLeg::from_facts_for_tests(
        100,
        Money::from_cents(1_000),
        500,
        Some(100),
    );
    let mut encoded = serde_json::to_value(leg).expect("execution leg must encode");
    encoded["legacy_parent_field"] = serde_json::json!(1);
    assert!(
        serde_json::from_value::<crate::plans::PlanExecutionLeg>(encoded).is_err(),
        "legacy parent mirror fields must be rejected by the leg contract"
    );
}

/// 唯一 owner 在途子单存档 fixture：计划 400 股、已成交 100、真实簿余量 300。
fn live_child_case() -> (GameSession, crate::plans::PlanId, StockId) {
    live_child_case_at_session(low_price_session())
}

fn live_child_case_at_session(
    session: GameSession,
) -> (GameSession, crate::plans::PlanId, StockId) {
    live_child_case_with_order(session, OrderId(1))
}

fn live_child_case_with_order(
    session: GameSession,
    child_order: OrderId,
) -> (GameSession, crate::plans::PlanId, StockId) {
    live_child_case_at_stock(session, child_order, StockId(0))
}

fn live_child_case_at_stock(
    mut session: GameSession,
    child_order: OrderId,
    code: StockId,
) -> (GameSession, crate::plans::PlanId, StockId) {
    let account = crate::AccountId(1);
    let plan_id = session
        .state
        .plans
        .create(crate::plans::PlanOpen {
            account,
            code,
            direction: Side::Buy,
            target: crate::plans::PlanTarget::ShareCount(400),
            opinion: crate::plans::PlanOpinion {
                signal_score_bp: 3_000,
                source: crate::plans::OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: crate::plans::Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .unwrap();
    session
        .state
        .plans
        .install_execution(plan_id, 400, Money::from_cents(1), 480)
        .unwrap();
    session
        .state
        .plans
        .record_child_submitted(account, &code, Side::Buy, child_order, 400, 0)
        .unwrap();
    session
        .state
        .plans
        .apply(
            plan_id,
            crate::plans::PlanEvent::ChildOrderFilled {
                order_id: child_order,
                qty: 100,
                child_complete: false,
                trading_day: 0,
            },
        )
        .unwrap();
    session
        .state
        .markets
        .get_mut(&code)
        .unwrap()
        .place(crate::Order {
            id: child_order,
            side: Side::Buy,
            price: Money::from_cents(1),
            qty: 300,
            original_qty: 400,
            filled_qty: 100,
            filled_value: Money::from_cents(100),
            owner: account,
            seq: 0,
        })
        .unwrap();
    session.state.next_order_id = child_order.0.checked_add(1).unwrap();
    session.hydrate_or_validate_envelope_ledger().unwrap();
    (session, plan_id, code)
}

#[test]
fn restore_rebuilds_remaining_from_live_book_when_serialized_value_is_stale() {
    let (authority, plan_id, _) = live_child_case();
    let saved = authority.save().unwrap();
    let mut encoded = serde_json::to_value(&saved).unwrap();
    // 序列化余量(1) < 真实订单余量(300)：restore 必须以真实簿为准。
    let plan_index = encoded["plans"]["plans"]
        .as_array()
        .unwrap()
        .iter()
        .position(|plan| plan["Investor"]["plan_id"] == serde_json::to_value(plan_id).unwrap())
        .unwrap();
    encoded["plans"]["plans"][plan_index]["Investor"]["execution"]["active_child_remaining_qty"] =
        serde_json::json!(1);
    let forged: crate::SaveSlot = serde_json::from_value(encoded).unwrap();
    let restored = GameSession::restore(&forged).expect("stale serialized remaining is rebuilt");
    assert_eq!(
        restored
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_remaining_qty(),
        Some(300)
    );
}

#[test]
fn restore_rebuilds_remaining_from_live_book_when_field_is_absent() {
    let (authority, plan_id, _) = live_child_case();
    let saved = authority.save().unwrap();
    let mut encoded = serde_json::to_value(&saved).unwrap();
    // 字段缺失：唯一 owner 从真实订单簿重建。
    let plan_index = encoded["plans"]["plans"]
        .as_array()
        .unwrap()
        .iter()
        .position(|plan| plan["Investor"]["plan_id"] == serde_json::to_value(plan_id).unwrap())
        .unwrap();
    encoded["plans"]["plans"][plan_index]["Investor"]["execution"]
        .as_object_mut()
        .unwrap()
        .remove("active_child_remaining_qty");
    let forged: crate::SaveSlot = serde_json::from_value(encoded).unwrap();
    let restored = GameSession::restore(&forged).expect("absent remaining is rebuilt");
    assert_eq!(
        restored
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_remaining_qty(),
        Some(300)
    );
}

#[test]
fn restore_rejects_live_exposure_beyond_target_with_fault2185() {
    let (authority, plan_id, code) = live_child_case();
    let saved = authority.save().unwrap();
    let mut encoded = serde_json::to_value(&saved).unwrap();
    // filled=350（≤ target 400，2144 不触发），真实余量 300 ⇒ exposure 650 > 400。
    let plan_index = encoded["plans"]["plans"]
        .as_array()
        .unwrap()
        .iter()
        .position(|plan| plan["Investor"]["plan_id"] == serde_json::to_value(plan_id).unwrap())
        .unwrap();
    encoded["plans"]["plans"][plan_index]["Investor"]["filled_qty"] = serde_json::json!(350);
    let forged: crate::SaveSlot = serde_json::from_value(encoded).unwrap();
    assert!(matches!(
        GameSession::restore(&forged),
        Err(SessionError::InvalidSave(fault)) if fault.code == 2185
            && fault.context == plan_id.error_context_with([u64::from(code.0)])
    ));
    assert!(authority.state.plans.plan(plan_id).is_ok());
}

#[test]
fn restore_rejects_inflated_serialized_remaining_with_fault2185() {
    let (authority, plan_id, code) = live_child_case();
    let saved = authority.save().unwrap();
    let mut encoded = serde_json::to_value(&saved).unwrap();
    // 序列化余量(999) > 真实余量(300)：虚增敞口直接拒绝。
    let plan_index = encoded["plans"]["plans"]
        .as_array()
        .unwrap()
        .iter()
        .position(|plan| plan["Investor"]["plan_id"] == serde_json::to_value(plan_id).unwrap())
        .unwrap();
    encoded["plans"]["plans"][plan_index]["Investor"]["execution"]["active_child_remaining_qty"] =
        serde_json::json!(999);
    let forged: crate::SaveSlot = serde_json::from_value(encoded).unwrap();
    assert!(matches!(
        GameSession::restore(&forged),
        Err(SessionError::InvalidSave(fault)) if fault.code == 2185
            && fault.context == plan_id.error_context_with([u64::from(code.0)])
    ));
}

#[test]
fn runtime_envelope_rejects_injected_derived_fields() {
    // D5 restore 链最后一层后，仍属派生面（restore 重建，拒绝注入）的
    // 是 live 资源镜像与 nominal；remaining/filled/limit/purse 已升格
    // 一等数值面（runtime 形态 desk 权威的唯一载体），在字段集内。
    for field in ["live", "nominal"] {
        let mut encoded = serde_json::json!({
            "key": { "account": "1", "stock": 0, "order": 1, "side": "Sell" },
            "charged": { "commission": "0", "stamp_tax": "0", "transfer_fee": "0" },
            "remaining_qty": 100,
            "filled_qty": 0,
            "filled_value": "0",
            "limit": "1000",
            "purse": "0"
        });
        serde_json::from_value::<SavedLiveEnvelope>(encoded.clone())
            .expect("完整当前 envelope 在注入派生字段前应可解码");
        encoded[field] = serde_json::json!(0);
        assert!(
            serde_json::from_value::<SavedLiveEnvelope>(encoded).is_err(),
            "legacy derived field {field} must be rejected"
        );
    }
}

#[test]
fn partial_plan_child_quantity_is_rebuilt_without_losing_fill_or_fee_history() {
    let mut source = low_price_session();
    let key = install_partially_filled_sell(&mut source);
    let plan_id = source
        .state
        .plans
        .create(crate::plans::PlanOpen {
            account: key.account,
            code: key.stock,
            direction: Side::Sell,
            target: crate::plans::PlanTarget::ShareCount(50_100),
            opinion: crate::plans::PlanOpinion {
                signal_score_bp: -3_000,
                source: crate::plans::OpinionSource::Blended,
            },
            confidence_bp: 8_000,
            urgency: crate::plans::Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .unwrap();
    source
        .state
        .plans
        .install_execution(plan_id, 50_100, Money::from_cents(1), 480)
        .unwrap();
    source
        .state
        .plans
        .record_child_submitted(key.account, &key.stock, Side::Sell, key.order, 50_002, 0)
        .unwrap();
    source
        .state
        .plans
        .apply(
            plan_id,
            crate::plans::PlanEvent::ChildOrderFilled {
                order_id: key.order,
                qty: 50_001,
                child_complete: false,
                trading_day: 0,
            },
        )
        .unwrap();
    let saved = source.save().expect("partially filled plan must save");
    let restored = GameSession::restore(&saved).expect("plan must rebuild from its live child");
    let plan = restored.state.plans.plan(plan_id).unwrap();
    assert_eq!(plan.active_child_remaining_qty(), Some(1));
    assert_eq!(plan.target(), crate::plans::PlanTarget::ShareCount(50_100));
    assert_eq!(plan.filled_qty(), 50_001);
    assert_eq!(
        restored.state.markets[&key.stock].resting_orders_for(key.account)[0].qty,
        1
    );
    assert_eq!(
        restored.state.envelope_ledger.get(&key).unwrap().audit(),
        source.state.envelope_ledger.get(&key).unwrap().audit()
    );
}

#[test]
fn seller_cumulative_nominal_and_charged_audit_survives_restore() {
    let mut source = low_price_session();
    install_partially_filled_sell(&mut source);
    let state = capture_runtime_state(&source).expect("seller fee debt must be persistable");
    let audit = source.project_live_envelopes().unwrap()[0].audit();
    let charged = state.live_envelopes[0].charged;

    assert_eq!(audit.filled_qty, 50_001);
    assert_eq!(audit.filled_value, Money::from_cents(50_001));
    assert_eq!(audit.nominal.commission, Money::from_cents(13));
    assert_eq!(audit.nominal.stamp_tax, Money::from_cents(25));
    assert_eq!(audit.nominal.transfer_fee, Money::from_cents(1));
    assert_eq!(charged.commission, Money::from_cents(13));
    assert_eq!(charged.stamp_tax, Money::from_cents(25));
    assert_eq!(charged.transfer_fee, Money::ZERO);

    let mut restored = low_price_session();
    install_partially_filled_sell(&mut restored);
    restore_runtime_state(&mut restored, &state).expect("seller fee debt must restore");
    assert_eq!(capture_runtime_state(&restored).unwrap(), state);
    restored
        .step()
        .expect("a restored path-dependent seller fee debt must survive the next tick");
}

#[test]
fn per_fill_priority_history_survives_restore_and_next_tick() {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.stocks[0].initial_price = Money::from_cents(1);
    setup.config.commission_rate = 0.0005;
    setup.config.commission_min = Money::ZERO;
    setup.simulation_policy_id = SIMULATION_POLICY_ID.to_owned();
    let mut source = GameSession::new(setup, 43).expect("fee-history fixture must be valid");
    let code = StockId(0);
    let key = EnvelopeKey {
        account: AccountId(1),
        stock: code,
        order: OrderId(1),
        side: Side::Sell,
    };
    let before_value = Money::from_cents(50_999);
    let nominal_before = FeeComponents {
        commission: source.state.setup.config.commission(before_value).unwrap(),
        stamp_tax: source.state.setup.config.stamp_tax(before_value).unwrap(),
        transfer_fee: source
            .state
            .setup
            .config
            .transfer_fee(before_value)
            .unwrap(),
    };
    let transition = FillTransition::sell(SellFillInput {
        config: &source.state.setup.config,
        fill_qty: 1,
        remaining_qty_after: 1,
        filled_value_before: before_value,
        gross_delta: Money::from_cents(1),
        nominal_before,
        charged_before: nominal_before,
    })
    .expect("one-cent leg must use the real seller transition");
    assert_eq!(transition.nominal_after.commission, Money::from_cents(26));
    assert_eq!(transition.nominal_after.stamp_tax, Money::from_cents(26));
    assert_eq!(transition.nominal_after.transfer_fee, Money::from_cents(1));
    assert_eq!(transition.charged_after.commission, Money::from_cents(26));
    assert_eq!(transition.charged_after.stamp_tax, Money::from_cents(25));
    assert_eq!(transition.charged_after.transfer_fee, Money::from_cents(1));

    source
        .fixture_account_mut(&key.account)
        .unwrap()
        .grant_position(code, 1, Money::from_cents(1))
        .unwrap();
    source
        .state
        .markets
        .get_mut(&code)
        .unwrap()
        .place(Order {
            id: key.order,
            side: key.side,
            price: Money::from_cents(1),
            qty: 1,
            original_qty: 51_001,
            filled_qty: 51_000,
            filled_value: Money::from_cents(51_000),
            owner: key.account,
            seq: 1,
        })
        .unwrap();
    source.state.next_order_id = 2;
    source.state.envelope_ledger = EnvelopeLedger::new(
        0,
        [Envelope::tick_start_existing(
            key,
            Money::ZERO,
            1,
            EnvelopeAudit {
                limit: Money::from_cents(1),
                remaining_qty: 1,
                filled_qty: 51_000,
                filled_value: Money::from_cents(51_000),
                nominal: transition.nominal_after,
                charged: transition.charged_after,
            },
        )],
    )
    .unwrap();

    let save = source.save().expect("path-dependent fee history must save");
    let mut restored =
        GameSession::restore(&save).expect("path-dependent fee history must restore");
    restored
        .step()
        .expect("path-dependent fee history must survive the next public tick");
}

#[test]
fn complete_restore_accepts_zero_cash_seller_with_live_envelope() {
    let mut source = gross_capped_fee_session();
    let key = install_unfilled_gross_capped_sell(&mut source);
    let mut save = source.save().expect("有效卖方费用欠额必须可存档");
    assert_eq!(
        save.runtime_state.live_envelopes[0].charged,
        SavedFeeComponents::default(),
        "an unfilled seller has no actual charges",
    );
    save.snapshot
        .accounts
        .get_mut(&key.account)
        .expect("saved seller must exist")
        .cash = Money::ZERO;

    let restored = GameSession::restore(&save)
        .expect("卖方 runtime_state envelope 只预留股份，不要求卖方现金");
    assert_eq!(
        restored
            .save()
            .expect("restored zero-cash seller must remain saveable")
            .runtime_state
            .live_envelopes[0]
            .charged,
        SavedFeeComponents::default(),
    );
}

#[test]
fn complete_restore_rejects_live_sell_when_edited_assets_cannot_cover_it() {
    let mut source = gross_capped_fee_session();
    let key = install_unfilled_gross_capped_sell(&mut source);
    let save = source.save().expect("有效卖方 runtime_state 必须可存档");

    let mut assets_tampered = save;
    assets_tampered
        .snapshot
        .accounts
        .get_mut(&key.account)
        .expect("saved seller must exist")
        .positions
        .get_mut(&key.stock)
        .expect("saved seller must hold the sold stock")
        .qty = 1;
    // fault2168：存档卖单股份预留超可卖（数值断言替代原文本 "over-reserve shares"）。
    assert_invalid_save(restore_error(&assets_tampered), 2168);
}

#[test]
fn real_step_settles_and_persists_gross_capped_seller_without_cash_reservation() {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.npcs.inst_count = 0;
    // D5 自成交拍板 A：retail 位承接卖家（双账户）。
    setup.npcs.retail_count = 1;
    setup.stocks[0].initial_price = Money::from_cents(1);
    setup.config.starting_cash = Money::from_cents(10_000);
    setup.simulation_policy_id = SIMULATION_POLICY_ID.to_owned();
    let code = StockId(0);
    let mut session = GameSession::new(setup, 42).expect("runtime_state fixture 必须有效");
    // D5 自成交拍板 A（双轨）：runtime 分支双账户（retail 位承接卖家——
    // desk 按 A 股自成交限制不撮同账户对手；旧管线缺口登记台账：旧管线
    // 缺自成交限制，随退役消亡）；默认分支保留原单账户形态（旧管线
    // 结算链的零售持仓 epoch 面对种子卖不适用——原序即原语义）。
    let runtime_mode = crate::runtime::step_runtime_enabled();
    let cash_before_fill;
    if runtime_mode {
        session
            .fixture_account_mut(&AccountId(1))
            .expect("retail seller must exist")
            // Sol 终审四审预留族：desk 卖种子组端扣减持仓（checked_sub）
            // 后，种子挂量不得超过持有（此前的 100 持有挂 200 卖依赖
            // 种子通道绕过校验——做空形态；改为足额持有，"余 100 在途"
            // 的部分成交形态不变）。
            .grant_position(code, 200, Money::from_cents(1))
            .expect("fixture holding must be valid");
        // fault2038（持仓必有经历）：测试中途 grant 的持仓需同步经历
        // 条目（真实流量的持仓来自构造期分配或买腿成交——各自带条目）。
        session
            .state
            .retail_experience
            .get_mut(&AccountId(1))
            .expect("retail seller must have an experience row")
            .initialize_holding_dated(
                &code,
                Some(Money::from_cents(1)),
                Money::from_cents(1),
                crate::experience::ExperienceMoment {
                    civil_date: session.state.civil_clock.current_date(),
                    market_minute: 0,
                    trading_day: 0,
                },
            )
            .expect("fixture experience entry must be valid");
        let mut seed_events = Vec::new();
        session.seed_order_for_test(
            AccountId(1),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1)),
                // 200 挂出、买 100——余 100 在途（"partially-filled seller
                // envelope must remain live" 的 runtime 形态）。
                qty: 200,
            },
            &mut seed_events,
        );
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(Money::from_cents(1)),
                    qty: 100,
                },
            )
            .unwrap();
        session
            .step()
            .expect("buyer crosses seeded seller tick must commit");
        let _cash_after_first_fill = session.state.accounts[&AccountId(0)].cash();
        // 双账户下买方首拍即付（gross 断言的"卖拍后现金"基线=首拍后值）。
        let gross_pre = Money::from_cents(100);
        let pre_cost = gross_pre
            .add(session.state.setup.config.commission(gross_pre).unwrap())
            .unwrap()
            .add(session.state.setup.config.transfer_fee(gross_pre).unwrap())
            .unwrap();
        cash_before_fill = session.state.accounts[&AccountId(0)]
            .cash()
            .add(pre_cost)
            .unwrap();
    } else {
        session
            .fixture_account_mut(&AccountId(0))
            .expect("player must exist")
            .grant_position(code, 200, Money::from_cents(1))
            .expect("fixture holding must be valid");
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(Money::from_cents(1)),
                    qty: 100,
                },
            )
            .unwrap();
        session.step().expect("buyer order tick must commit");
        cash_before_fill = session.state.accounts[&AccountId(0)].cash();
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(Money::from_cents(1)),
                    qty: 200,
                },
            )
            .unwrap();
        session.step().expect("partial-fill tick must commit");
    }
    // 默认分支后续断言的"卖拍后现金"——runtime 分支已推到等价基线。
    let gross = Money::from_cents(100);
    let expected_buy_cost = gross
        .add(session.state.setup.config.commission(gross).unwrap())
        .unwrap()
        .add(session.state.setup.config.transfer_fee(gross).unwrap())
        .unwrap();
    assert_eq!(
        session.state.accounts[&AccountId(0)].cash(),
        cash_before_fill.sub(expected_buy_cost).unwrap(),
        "seller receives gross minus the capped charge, which is zero for this one-yuan leg",
    );

    let partial = session
        .save()
        .expect("real partial-fill quiet point must save");
    assert_eq!(
        session.snapshot().accounts[&AccountId(0)].reserved_cash,
        Money::ZERO,
    );
    let seller = partial
        .runtime_state
        .live_envelopes
        .iter()
        .find(|envelope| envelope.key.side == Side::Sell)
        .expect("partially-filled seller envelope must remain live");
    assert_eq!(seller.charged.commission, gross);
    let audit = session.project_live_envelopes().unwrap()[0].audit();
    assert_eq!(audit.filled_value, gross);
    assert!(audit.nominal.commission > seller.charged.commission);

    let mut restored = GameSession::restore(&partial).expect("real partial-fill save must restore");
    for candidate in [&mut session, &mut restored] {
        candidate
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(Money::from_cents(1)),
                    qty: 100,
                },
            )
            .unwrap();
    }
    let uninterrupted_events = session
        .step()
        .expect("uninterrupted continuation must commit");
    let restored_events = restored.step().expect("restored continuation must commit");
    assert_eq!(
        serde_json::to_vec(&uninterrupted_events).unwrap(),
        serde_json::to_vec(&restored_events).unwrap(),
    );
    assert_eq!(
        serde_json::to_vec(&session.save().expect("uninterrupted save")).unwrap(),
        serde_json::to_vec(&restored.save().expect("restored save")).unwrap(),
    );
}

#[test]
fn same_tick_routes_advance_one_seller_fee_debt_without_reusing_tick_start_audit() {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.npcs.inst_count = 0;
    // D5 自成交拍板 A：retail 位承接卖家（双账户）。
    setup.npcs.retail_count = 1;
    setup.stocks[0].initial_price = Money::from_cents(1);
    setup.config.starting_cash = Money::from_cents(20_000);
    setup.simulation_policy_id = SIMULATION_POLICY_ID.to_owned();
    let code = StockId(0);
    let mut session = GameSession::new(setup, 43).expect("runtime_state fixture 必须有效");
    // D5 自成交拍板 A（双轨）：runtime=retail 位双账户种子卖（desk A 股
    // 自成交限制；旧管线缺口登记台账）；默认=原玩家单账户 enqueue（旧
    // 管线结算 epoch 面对种子卖不适用）。
    if crate::runtime::step_runtime_enabled() {
        session
            .fixture_account_mut(&AccountId(1))
            .expect("retail seller must exist")
            .grant_position(code, 1_300, Money::from_cents(1))
            .expect("fixture holding must be valid");
        // 直接注入持仓时，同步登记该持仓的经历生命周期。
        session
            .state
            .retail_experience
            .get_mut(&AccountId(1))
            .expect("retail seller must have an experience row")
            .initialize_holding_dated(
                &code,
                Some(Money::from_cents(1)),
                Money::from_cents(1),
                crate::experience::ExperienceMoment {
                    civil_date: session.state.civil_clock.current_date(),
                    market_minute: 0,
                    trading_day: 0,
                },
            )
            .expect("fixture experience entry must be valid");
        let mut seed_events = Vec::new();
        session.seed_order_for_test(
            AccountId(1),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1)),
                qty: 1_300,
            },
            &mut seed_events,
        );
    } else {
        session
            .fixture_account_mut(&AccountId(0))
            .expect("player must exist")
            .grant_position(code, 1_300, Money::from_cents(1))
            .expect("fixture holding must be valid");
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(Money::from_cents(1)),
                    qty: 1_300,
                },
            )
            .unwrap();
    }
    session.step().expect("resting seller tick must commit");

    for qty in [100, 1_000] {
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(Money::from_cents(1)),
                    qty,
                },
            )
            .unwrap();
    }
    let events = session
        .step()
        .expect("both incoming routes must share one cumulative seller audit");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::Trade { .. }))
            .count(),
        2,
    );
    assert!(events
        .iter()
        .all(|event| !matches!(event, Event::SettlementError { .. })));

    let save = session
        .save()
        .expect("same-tick debt recovery must end at a save quiet point");
    let seller = save
        .runtime_state
        .live_envelopes
        .iter()
        .find(|envelope| envelope.key.side == Side::Sell)
        .expect("the seller must remain partially live");
    let first_gross = Money::from_cents(100);
    let first_nominal = session.state.setup.config.commission(first_gross).unwrap();
    assert!(
        first_nominal > first_gross,
        "the first leg must create minimum-commission debt",
    );
    assert_eq!(
        seller.charged,
        saved_fee_components(session.project_live_envelopes().unwrap()[0].audit().nominal),
        "the larger second route must recover the first route's unpaid nominal fee",
    );
    assert_eq!(
        session.project_live_envelopes().unwrap()[0]
            .audit()
            .remaining_qty,
        200
    );
}

#[test]
fn same_tick_new_seller_route_creates_and_advances_cumulative_fee_audit() {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.npcs.inst_count = 0;
    // D5 自成交拍板 A：retail 位承接卖家（双账户）。
    setup.npcs.retail_count = 1;
    setup.stocks[0].initial_price = Money::from_cents(1);
    setup.config.starting_cash = Money::from_cents(20_000);
    setup.simulation_policy_id = SIMULATION_POLICY_ID.to_owned();
    let code = StockId(0);
    let mut session = GameSession::new(setup, 44).expect("runtime_state fixture 必须有效");
    // D5 自成交拍板 A（双轨）：runtime=retail 位双账户种子卖（同上登记）；
    // 默认=原玩家单账户（同拍三单——旧管线结算 epoch 面对种子卖不适用）。
    if crate::runtime::step_runtime_enabled() {
        session
            .fixture_account_mut(&AccountId(1))
            .expect("retail seller must exist")
            .grant_position(code, 1_300, Money::from_cents(1))
            .expect("fixture holding must be valid");
        // 直接注入持仓时，同步登记该持仓的经历生命周期。
        session
            .state
            .retail_experience
            .get_mut(&AccountId(1))
            .expect("retail seller must have an experience row")
            .initialize_holding_dated(
                &code,
                Some(Money::from_cents(1)),
                Money::from_cents(1),
                crate::experience::ExperienceMoment {
                    civil_date: session.state.civil_clock.current_date(),
                    market_minute: 0,
                    trading_day: 0,
                },
            )
            .expect("fixture experience entry must be valid");
        let mut seed_events = Vec::new();
        session.seed_order_for_test(
            AccountId(1),
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1)),
                qty: 1_300,
            },
            &mut seed_events,
        );
    } else {
        session
            .fixture_account_mut(&AccountId(0))
            .expect("player must exist")
            .grant_position(code, 1_300, Money::from_cents(1))
            .expect("fixture holding must be valid");
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(Money::from_cents(1)),
                    qty: 1_300,
                },
            )
            .unwrap();
    }
    for qty in [100, 1_000] {
        session
            .enqueue_player_intent(
                AccountId(0),
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(Money::from_cents(1)),
                    qty,
                },
            )
            .unwrap();
    }

    let events = session
        .step()
        .expect("new seller and both incoming routes must commit in one tick");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::Trade { .. }))
            .count(),
        2,
    );
    assert!(events
        .iter()
        .all(|event| !matches!(event, Event::SettlementError { .. })));

    let save = session
        .save()
        .expect("same-tick new seller audit must end at a save quiet point");
    let seller = save
        .runtime_state
        .live_envelopes
        .iter()
        .find(|envelope| envelope.key.side == Side::Sell)
        .expect("the new seller must remain partially live");
    assert_eq!(
        seller.charged,
        saved_fee_components(session.project_live_envelopes().unwrap()[0].audit().nominal)
    );
    assert_eq!(
        session.project_live_envelopes().unwrap()[0]
            .audit()
            .remaining_qty,
        200
    );
}

#[test]
fn negative_charged_fee_component_is_rejected_as_corrupt_save() {
    let mut session = low_price_session();
    install_partially_filled_sell(&mut session);
    let mut state = capture_runtime_state(&session).unwrap();
    state.live_envelopes[0].charged.transfer_fee = Money::from_cents(-1);

    // fault2225：费用审计含负分量（数值断言替代原文本 "negative component"）。
    assert_invalid_save(validate_runtime_state(&session, &state).unwrap_err(), 2225);
}

#[test]
fn charged_fee_component_above_nominal_is_rejected_as_corrupt_save() {
    let mut session = low_price_session();
    install_partially_filled_sell(&mut session);
    let mut state = capture_runtime_state(&session).unwrap();
    state.live_envelopes[0].charged.transfer_fee = Money::from_cents(2);

    // fault2228：信封累计收费审计不一致（数值断言替代原文本 "inconsistent cumulative charged fee audit"）。
    assert_invalid_save(validate_runtime_state(&session, &state).unwrap_err(), 2228);
}

#[test]
fn cumulative_charged_components_do_not_reconstruct_per_fill_priority() {
    let mut session = low_price_session();
    install_partially_filled_sell(&mut session);
    let mut state = capture_runtime_state(&session).unwrap();
    let charged = &mut state.live_envelopes[0].charged;
    charged.commission = Money::from_cents(12);
    charged.transfer_fee = Money::from_cents(1);

    validate_runtime_state(&session, &state)
        .expect("cumulative fee components cannot reveal historical per-fill priority");
}

#[test]
fn charged_fee_total_above_gross_is_rejected_when_components_are_within_nominal() {
    let mut session = gross_capped_fee_session();
    install_gross_capped_sell(&mut session);
    let mut state = capture_runtime_state(&session).unwrap();
    state.live_envelopes[0].charged.commission = Money::from_cents(101);

    assert_invalid_save(validate_runtime_state(&session, &state).unwrap_err(), 2228);
}

#[test]
fn receipt_gap_is_rejected_as_corrupt_save() {
    let session = session_with_runtime_state();
    let mut state = capture_runtime_state(&session).unwrap();
    state.next_receipt_base = 1;

    // fault2202：散户投影回执前缀重建失败（数值断言替代原文本 "receipt prefix"）。
    assert_invalid_save(validate_runtime_state(&session, &state).unwrap_err(), 2202);
}

#[test]
fn receipt_history_rejects_unknown_or_future_envelope_identity() {
    let mut session = session_with_runtime_state();
    let envelope = install_live_buy(&mut session);
    install_receipt_prefix(&mut session, envelope);
    let state = capture_runtime_state(&session).unwrap();

    let mut unknown_account = state.clone();
    unknown_account.retail_projection_seen[0]
        .local_key
        .transition
        .envelope
        .account = AccountId(999);
    // fault2212：回执引用未知账户（数值断言替代原文本 "unknown account"）。
    assert_invalid_save(
        validate_runtime_state(&session, &unknown_account).unwrap_err(),
        2212,
    );

    let mut unknown_stock = state.clone();
    unknown_stock.retail_projection_seen[0]
        .local_key
        .transition
        .envelope
        .stock = StockId(9);
    // fault2213：回执引用未知股票（数值断言替代原文本 "unknown stock"）。
    assert_invalid_save(
        validate_runtime_state(&session, &unknown_stock).unwrap_err(),
        2213,
    );

    let mut zero_order = state.clone();
    zero_order.retail_projection_seen[0]
        .local_key
        .transition
        .envelope
        .order = OrderId(0);
    // fault2214：回执订单 id 越界（数值断言替代原文本 "invalid order"，order id = 0）。
    assert_invalid_save(
        validate_runtime_state(&session, &zero_order).unwrap_err(),
        2214,
    );

    let mut future_order = state;
    future_order.retail_projection_seen[0]
        .local_key
        .transition
        .envelope
        .order = OrderId(session.state.next_order_id);
    // fault2214：回执订单 id 越界（数值断言替代原文本 "invalid order"，order id ≥ next_order_id）。
    assert_invalid_save(
        validate_runtime_state(&session, &future_order).unwrap_err(),
        2214,
    );
}

#[test]
fn duplicate_live_envelope_key_is_rejected_as_noncanonical() {
    let mut session = session_with_runtime_state();
    install_live_buy(&mut session);
    let mut state = capture_runtime_state(&session).unwrap();
    state.live_envelopes.push(state.live_envelopes[0].clone());

    // fault2217：活跃信封非规范键严格序（数值断言替代原文本 "strict canonical key order"）。
    assert_invalid_save(validate_runtime_state(&session, &state).unwrap_err(), 2217);
}

#[test]
fn live_envelope_tampering_is_rejected_without_partial_restore() {
    let mut source = session_with_runtime_state();
    install_live_buy(&mut source);
    let mut state = capture_runtime_state(&source).unwrap();
    state.live_envelopes[0].charged.commission = Money::from_cents(1);

    let mut target = session_with_runtime_state();
    install_live_buy(&mut target);
    let before = capture_runtime_state(&target).unwrap();
    // fault2228：信封累计收费审计不一致（数值断言替代原文本 "inconsistent cumulative charged fee audit"）。
    assert_invalid_save(
        restore_runtime_state(&mut target, &state).unwrap_err(),
        2228,
    );
    assert_eq!(capture_runtime_state(&target).unwrap(), before);
}

#[test]
fn poisoned_marker_and_unknown_runtime_fields_fail_closed() {
    let session = session_with_runtime_state();
    let mut state = capture_runtime_state(&session).unwrap();
    state.poisoned = true;
    // fault2200：runtime_state 显式拒绝 poisoned 会话状态（数值断言替代原文本 "poisoned"）。
    assert_invalid_save(validate_runtime_state(&session, &state).unwrap_err(), 2200);

    let mut encoded = serde_json::to_value(capture_runtime_state(&session).unwrap()).unwrap();
    encoded
        .as_object_mut()
        .expect("runtime DTO must encode as an object")
        .insert("unexpected".to_owned(), serde_json::Value::Bool(true));
    assert!(serde_json::from_value::<SavedRuntimeState>(encoded).is_err());
}

#[test]
fn decode_rejects_unknown_nested_strategy_state_fields() {
    let session = session_with_runtime_state();
    let mut encoded =
        serde_json::to_value(session.save().expect("健康 runtime_state 存档")).unwrap();
    let states = encoded["runtime_state"]["strategy_states"]
        .as_object_mut()
        .expect("strategy states must encode as an object");
    let state = states
        .values_mut()
        .next()
        .expect("fixture must contain a production strategy")
        .as_object_mut()
        .expect("StrategyState must encode as a tagged object");
    let payload = state
        .values_mut()
        .next()
        .expect("StrategyState must contain one payload")
        .as_object_mut()
        .expect("strategy payload must encode as an object");
    payload.insert("unexpected".to_owned(), serde_json::Value::Bool(true));
    let bytes = serde_json::to_vec(&encoded).unwrap();

    let error = decode_save_slot(&bytes, &SaveDecodeLimits::default())
        .expect_err("unknown nested strategy state fields must fail closed");
    // fault2080：存档 JSON 不可解码（数值断言替代原文本 "unknown field"）。
    assert_invalid_save(error, 2080);
}

#[test]
fn decode_rejects_noncanonical_strategy_float_bit_strings() {
    let session = session_with_runtime_state();
    let pristine = serde_json::to_value(session.save().expect("健康 runtime_state 存档")).unwrap();
    for malformed in ["0", "3FF0000000000000"] {
        let mut encoded = pristine.clone();
        let states = encoded["runtime_state"]["strategy_states"]
            .as_object_mut()
            .expect("strategy states must encode as an object");
        let payload = states
            .values_mut()
            .next()
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|state| state.values_mut().next())
            .and_then(serde_json::Value::as_object_mut)
            .expect("fixture strategy must encode an object payload");
        payload.insert(
            "base_observation_probability".to_owned(),
            serde_json::Value::String(malformed.to_owned()),
        );
        let bytes = serde_json::to_vec(&encoded).unwrap();

        let error = decode_save_slot(&bytes, &SaveDecodeLimits::default())
            .expect_err("noncanonical exact-float strings must fail closed");
        // fault2080：存档 JSON 不可解码（数值断言替代原文本 "16 lowercase hexadecimal digits"）。
        assert_invalid_save(error, 2080);
    }
}

#[test]
fn decode_rejects_strategy_integers_outside_javascript_safe_range() {
    let mut hot_setup = super::super::npc_working_quote_tests::quote_setup(0);
    hot_setup.simulation_policy_id = SIMULATION_POLICY_ID.to_owned();
    hot_setup.npcs.inst_count = 0;
    hot_setup.npcs.hot_count = 1;
    let hot_session = GameSession::new(hot_setup, 42).expect("hot runtime_state fixture 必须有效");
    let mut save_json =
        serde_json::to_value(hot_session.save().expect("healthy hot save")).unwrap();
    let saved_strategy = save_json["runtime_state"]["strategy_states"]
        .as_object_mut()
        .and_then(|states| states.values_mut().next())
        .and_then(|state| state.get_mut("Momentum"))
        .and_then(serde_json::Value::as_object_mut)
        .expect("hot fixture must contain Momentum state");
    saved_strategy.insert(
        "lookback".to_owned(),
        serde_json::Value::Number(9_007_199_254_740_992_u64.into()),
    );

    let hot = crate::strategy::StrategyState::Momentum(
        crate::MomentumStrategy::new(2, 0.02, 100).unwrap(),
    );
    let mut hot_json = serde_json::to_value(hot).unwrap();
    hot_json["Momentum"]["lookback"] = serde_json::Value::Number(9_007_199_254_740_991_u64.into());
    serde_json::from_value::<crate::strategy::StrategyState>(hot_json.clone())
        .expect("maximum JavaScript-safe strategy integer must decode");
    hot_json["Momentum"]["lookback"] = serde_json::Value::Number(9_007_199_254_740_992_u64.into());

    let save_error = decode_save_slot(
        &serde_json::to_vec(&save_json).unwrap(),
        &SaveDecodeLimits::default(),
    )
    .expect_err("unsafe Momentum integer in a save must be rejected");
    // fault2080：存档 JSON 不可解码（数值断言替代原文本 "JavaScript safe integer range"）。
    assert_invalid_save(save_error, 2080);

    let state_error = serde_json::from_slice::<crate::strategy::StrategyState>(
        &serde_json::to_vec(&hot_json).unwrap(),
    )
    .expect_err("unsafe Momentum integer must be rejected");
    assert!(
        state_error
            .to_string()
            .contains("JavaScript safe integer range"),
        "unexpected unsafe-integer error: {state_error}"
    );
}

#[test]
fn restore_rejects_future_watchlist_clock_even_after_pruning() {
    let session = session_with_runtime_state();
    let now = session.current_market_minute();
    let mut save = session.save().unwrap();
    let owner = *save.watchlists.keys().next().expect("应有 NPC 关注表");
    let list = save.watchlists.get_mut(&owner).unwrap();
    list.record_attention(&StockId(0), now, now).unwrap();
    GameSession::restore(&save).expect("当前时刻允许关注");
    save.watchlists.get_mut(&owner).unwrap().latest_attention_minute = now + 1;
    let bytes = serde_json::to_vec(&save).unwrap();
    let mut decoded = decode_save_slot(&bytes, &SaveDecodeLimits::default())
        .expect("条目没有超过关注列表时钟，能通过结构解码");
    for clear in [false, true] {
        if clear {
            decoded.watchlists.get_mut(&owner).unwrap().stocks.clear();
        }
        assert!(matches!(
            restore_error(&decoded),
            SessionError::InvalidSave(fault)
                if fault.code == 2186 && fault.context == vec![owner.0, now + 1, now]
        ));
    }
}

#[test]
fn restore_rejects_watchlist_entry_after_clock_in_memory() {
    let session = session_with_runtime_state();
    let now = session.current_market_minute();
    let mut save = session.save().unwrap();
    let owner = *save.watchlists.keys().next().expect("应有 NPC 关注表");
    let list = save.watchlists.get_mut(&owner).unwrap();
    list.record_attention(&StockId(0), now + 1, now + 1).unwrap();
    list.latest_attention_minute = now;
    assert!(matches!(
        restore_error(&save),
        SessionError::InvalidSave(fault)
            if fault.code == 2187 && fault.context == vec![owner.0, 0, now + 1, now]
    ));
}

#[test]
fn restore_rejects_strategy_attention_probability_drift() {
    let session = session_with_runtime_state();
    let mut encoded =
        serde_json::to_value(session.save().expect("健康 runtime_state 存档")).unwrap();
    let states = encoded["runtime_state"]["strategy_states"]
        .as_object_mut()
        .expect("strategy states must encode as an object");
    let payload = states
        .values_mut()
        .next()
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|state| state.values_mut().next())
        .and_then(serde_json::Value::as_object_mut)
        .expect("fixture strategy must encode an object payload");
    payload.insert(
        "base_observation_probability".to_owned(),
        serde_json::Value::String("3fe0000000000000".to_owned()),
    );
    let bytes = serde_json::to_vec(&encoded).unwrap();
    let decoded = decode_save_slot(&bytes, &SaveDecodeLimits::default())
        .expect("canonical same-profile StrategyState must decode");

    let error = restore_error(&decoded);
    // fault2210：基础观察概率与 NPC 关注概率不一致（数值断言替代原文本
    // "disagrees with NPC attention probability"）。
    assert_invalid_save(error, 2210);
}

#[test]
fn restore_accepts_one_ulp_cross_platform_base_probability_when_saved_pair_matches() {
    // 复现跨平台存档（例如 Linux glibc exp_m1 生成的存档在 Windows UCRT 上读档）：
    // 存档内 npc_attention.base_probability 与 runtime_state.strategy_states.base_observation_probability
    // 彼此逐位一致，仅与当前平台重新计算的 reconstructed 差 1 ULP（落在 JSON/libm 往返容差内）。
    // 恢复时必须保留存档内一致的 base_probability，不能用本机 reconstructed 覆盖后再报 fault2210。
    let session = session_with_runtime_state();
    let mut save = session.save().expect("健康 runtime_state 存档");
    let (&account, state) = save
        .runtime_state
        .strategy_states
        .iter_mut()
        .next()
        .expect("fixture must have at least one NPC strategy");
    let orig = state.base_observation_probability();
    let shifted = f64::from_bits(orig.to_bits() + 1);
    assert!(shifted.is_finite() && shifted > 0.0 && shifted <= 1.0);
    state.set_base_observation_probability(shifted);
    save.npc_attention
        .get_mut(&account)
        .expect("attention state must exist for NPC strategy account")
        .base_probability = shifted;

    let restored = GameSession::restore(&save)
        .expect("跨平台 1-ULP 偏差且档内 attention 与 strategy 逐位一致时必须正常读档");
    assert_eq!(
        restored.state.npc_attention[&account]
            .base_probability
            .to_bits(),
        shifted.to_bits()
    );
    assert_eq!(
        restored.state.accounts[&account]
            .strategy()
            .unwrap()
            .base_observation_probability()
            .to_bits(),
        shifted.to_bits()
    );
}

#[test]
fn strategy_state_identity_tampering_is_rejected() {
    let session = session_with_runtime_state();
    let mut state = capture_runtime_state(&session).unwrap();
    state.strategy_states.insert(
        AccountId(1),
        crate::strategy::StrategyState::Momentum(
            crate::MomentumStrategy::new(5, 0.02, 100).unwrap(),
        ),
    );

    // fault2208：策略状态改变确定性策略身份（数值断言替代原文本 "deterministic strategy identity"）。
    assert_invalid_save(validate_runtime_state(&session, &state).unwrap_err(), 2208);
}

#[test]
fn capture_rejects_poisoned_session_without_emitting_a_dto() {
    let mut session = session_with_runtime_state();
    let fatal = StepFatal::InvariantViolation {
        description: "fixture poison".to_owned(),
        location: "persistence::saved_runtime_tests".to_owned(),
    };
    session.poison = Some(fatal.clone());

    assert_eq!(capture_runtime_state(&session).unwrap_err(), fatal);
}

#[test]
fn cumulative_fee_audit_buyer_requires_every_nominal_component() {
    let config = GameConfig::proposed_defaults();
    let gross = Money::from_cents(100_000);
    let nominal = CumulativeFeeAudit {
        side: Side::Buy,
        filled_value: gross,
        charged: SavedFeeComponents::default(),
    }
    .nominal(&config)
    .unwrap();
    assert!(CumulativeFeeAudit {
        side: Side::Buy,
        filled_value: gross,
        charged: nominal
    }
    .validate(&config, false)
    .unwrap());
    for charged in [
        SavedFeeComponents {
            commission: nominal.commission.sub(Money::from_cents(1)).unwrap(),
            ..nominal
        },
        SavedFeeComponents {
            transfer_fee: Money::ZERO,
            ..nominal
        },
        SavedFeeComponents {
            stamp_tax: Money::from_cents(1),
            ..nominal
        },
    ] {
        assert!(!CumulativeFeeAudit {
            side: Side::Buy,
            filled_value: gross,
            charged
        }
        .validate(&config, false)
        .unwrap());
    }
}

#[test]
fn cumulative_fee_audit_zero_and_negative_gross_keep_existing_boundaries() {
    let config = GameConfig::proposed_defaults();
    for side in [Side::Buy, Side::Sell] {
        let zero = CumulativeFeeAudit {
            side,
            filled_value: Money::ZERO,
            charged: SavedFeeComponents::default(),
        };
        assert_eq!(
            zero.nominal(&config).unwrap(),
            SavedFeeComponents::default()
        );
        assert!(zero.validate(&config, false).unwrap());
        let negative = CumulativeFeeAudit {
            side,
            filled_value: Money::from_cents(-1),
            charged: SavedFeeComponents::default(),
        };
        // fault2229：已成交金额不可为负（数值断言替代原文本 "saved filled value cannot be negative"）。
        assert_invalid_save(negative.nominal(&config).unwrap_err(), 2229);
    }
}

#[test]
fn saved_receipt_source_accepts_quote_expiry_and_rejects_old_tag() {
    let source = SavedReceiptSource::QuoteExpiry(7);
    assert_eq!(
        serde_json::to_value(source).unwrap(),
        serde_json::json!({ "QuoteExpiry": 7 })
    );
    assert!(
        serde_json::from_value::<SavedReceiptSource>(serde_json::json!({ "P0Expiry": 7 })).is_err()
    );
}

#[test]
fn save_slot_uses_current_structure_and_rejects_legacy_runtime_key() {
    let session = session_with_runtime_state();
    let encoded = serde_json::to_value(session.save().unwrap()).unwrap();
    assert!(encoded.get("schema_version").is_none());
    assert!(encoded.get("runtime_state").is_some());
    assert!(encoded.get("runtime_v2").is_none());
    let mut legacy = encoded;
    let runtime = legacy
        .as_object_mut()
        .unwrap()
        .remove("runtime_state")
        .unwrap();
    legacy
        .as_object_mut()
        .unwrap()
        .insert("runtime_v2".to_owned(), runtime);
    assert!(serde_json::from_value::<SaveSlot>(legacy).is_err());
}

// ═══ Sol 五审重送件 1/2：真实数量与累计费用贯穿 + restore 后续成交 ═══

/// 五审判决静态反例（动态化）：限价 1000 买 200，价优成交 100@990——
/// 存档侧 filled_value÷限价 换算 filled_qty 不成立（99≠100，判决表）；
/// restore 接管链 DeskRestingSeed 此前不携带累计成交额/费用（desk 种子
/// 归零），续填余量会重算最低佣金（charge 100_501 > purse 100_001——
/// purse 不足显式失败）。本测静态断言真实数量贯穿 + 恢复后续成交链路。
#[test]
fn restore_carries_true_fill_facts_and_continues_buy_with_cumulative_fees() {
    // runtime 专属契约（desk 权威累计域的贯穿链）；旧管线模式无该链路
    // ——同 real_step_settles 的 runtime_mode 双轨先例，此处整体跳过。
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 1;
    setup.stocks[0].initial_price = crate::money::Money::from_cents(1_000);
    setup.config.starting_cash = crate::money::Money::from_cents(1_000_000);
    let code = StockId(0);
    let mut session = GameSession::new(setup, 42).expect("fixture 必须有效");
    // 卖方 NPC：200 股 + fault2038 经历条目；注意力推后（不自发交易）。
    session
        .fixture_account_mut(&AccountId(1))
        .expect("retail seller must exist")
        .grant_position(code, 400, crate::money::Money::from_cents(990))
        .expect("fixture holding must be valid");
    session
        .state
        .retail_experience
        .get_mut(&AccountId(1))
        .expect("retail seller must have an experience row")
        .initialize_holding_dated(
            &code,
            Some(crate::money::Money::from_cents(990)),
            crate::money::Money::from_cents(990),
            crate::experience::ExperienceMoment {
                civil_date: session.state.civil_clock.current_date(),
                market_minute: 0,
                trading_day: 0,
            },
        )
        .expect("fixture experience entry must be valid");
    if let Some(attention) = session.state.npc_attention.get_mut(&AccountId(1)) {
        attention.next_attention_candidate_tick = 10;
    }
    // 三段链（Sol 五审复核阻断 2 回归）：玩家限价 1000 买 300；每段
    // 卖方挂 100@990 → 价优/平价各成交 100，段间 save/restore——
    // 多笔部分成交的**中间静点**（第二次 restore 时 charged 累计若按
    // 每笔完整 nominal 叠加（两笔各 500=1000）超过累计 nominal（500）
    // → verified_live 拒绝 → fault2220 显红）。
    let mut current = session;
    let mut expected_filled = 0u64;
    for leg in 1..=3u32 {
        let mut seed_events = Vec::new();
        if leg == 1 {
            current.seed_order_for_test(
                AccountId(1),
                Intent::PlaceLimit {
                    code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(crate::money::Money::from_cents(990)),
                    qty: 100,
                },
                &mut seed_events,
            );
            current
                .enqueue_player_intent(
                    AccountId(0),
                    Intent::PlaceLimit {
                        code,
                        side: Side::Buy,
                        price: LimitPrice::Fixed(crate::money::Money::from_cents(1_000)),
                        qty: 300,
                    },
                )
                .expect("玩家买单入队");
        } else {
            current.seed_order_for_test(
                AccountId(1),
                Intent::PlaceLimit {
                    code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(crate::money::Money::from_cents(990)),
                    qty: 100,
                },
                &mut seed_events,
            );
        }
        current.step().expect("段内步进必须成功");
        expected_filled += 100;
        // 段末静点：真实数量/累计额断言（leg1 即判决反例——价优换算
        // 99_000÷1000=99 显红）。leg3 全成离册——余量断言仅前两段。
        let save = current.save().expect("段末静点存档");
        let remaining = 300 - expected_filled;
        if remaining > 0 {
            let buy = save
                .resting_orders
                .get(&code)
                .and_then(|orders| {
                    orders
                        .iter()
                        .find(|order| order.owner == AccountId(0) && order.side == Side::Buy)
                })
                .unwrap_or_else(|| panic!("leg{leg} 买余量在册"));
            assert_eq!(buy.qty, remaining, "leg{leg} 余量");
            assert_eq!(
                buy.filled_qty, expected_filled,
                "leg{leg} 真实成交数量贯穿（价优换算不成立——判决反例 99）"
            );
            assert_eq!(buy.original_qty, 300, "原始委托量=余量+真实成交量");
            if leg == 1 {
                assert_eq!(buy.filled_value, crate::money::Money::from_cents(99_000));
            }
        }
        // 段间往返（含最终段后的档恢复）——中间静点的信封审计
        //（charged 边际 telescoping==nominal(累计)）在此显红。
        let restored = GameSession::restore(&save)
            .unwrap_or_else(|e| panic!("leg{leg} 静点恢复失败（累计审计口径）：{e}"));
        current = restored;
        if leg < 3 {
            current.step().expect("恢复后首拍（驱动器构造/种子装载）");
        }
    }
    assert!(
        current
            .save()
            .expect("期末存档")
            .resting_orders
            .get(&code)
            .map(|orders| orders.is_empty())
            .unwrap_or(true),
        "期末无余量"
    );
    assert_eq!(
        current
            .account(AccountId(0))
            .expect("玩家在")
            .positions()
            .get(&code)
            .expect("持仓在")
            .qty(),
        300,
        "期末买家 300 股"
    );
}

/// Sol 五审复核阻断 1 回归：adopt（旧簿档）的部分成交买腿——种子
/// purse 必须取信封精确 escrow（buy_order_reservation(限价, 余量,
/// **真实累计成交额**)）。此前按零成交额式计算：种子 100_501 vs
/// 精确 100_001，静点存档的 verified_live 期望失配 → fault2220。
#[test]
fn v5_adopt_partial_buy_seeds_exact_escrow_and_survives_quiet_save() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 1;
    setup.config.starting_cash = crate::money::Money::from_cents(1_000_000);
    let code = StockId(0);
    let base = GameSession::new(setup, 42).expect("fixture 必须有效");
    let mut save = base.save().expect("基线档");
    {
        let account = save
            .snapshot
            .accounts
            .get_mut(&AccountId(1))
            .expect("NPC 买方");
        account.cash = crate::money::Money::from_cents(500_000);
        account.positions.insert(
            code,
            crate::session::PositionSnap {
                qty: 100,
                t1_locked: 0,
                invested_cents: 99_000,
                recovered_cents: 0,
            },
        );
    }
    // fault2038：已成交持仓的经历条目；注意力推后（不自发交易）。
    save.retail_experience
        .get_mut(&AccountId(1))
        .expect("经历行在")
        .initialize_holding_dated(
            &code,
            Some(crate::money::Money::from_cents(990)),
            crate::money::Money::from_cents(990),
            crate::experience::ExperienceMoment {
                civil_date: save.setup.start_date,
                market_minute: 0,
                trading_day: 0,
            },
        )
        .expect("经历条目合法");
    if let Some(attention) = save.npc_attention.get_mut(&AccountId(1)) {
        attention.next_attention_candidate_tick = 10;
    }
    // 部分成交买腿（100@990 已成交、余 100@1000）——旧簿档（adopt 形态）。
    save.resting_orders.insert(
        code,
        vec![Order {
            id: OrderId(1),
            side: Side::Buy,
            price: crate::money::Money::from_cents(1_000),
            qty: 100,
            original_qty: 200,
            filled_qty: 100,
            filled_value: crate::money::Money::from_cents(99_000),
            owner: AccountId(1),
            seq: 1,
        }],
    );
    // 簿序游标覆盖 crafted 序号（restore_resting_orders 的 seq<next 校验）。
    save.book_next_sequences.insert(code, 2);
    save.next_order_id = 2;
    // 活跃信封（fault2226 集合一致）：escrow=buy_order_reservation(限价,
    // 余量, 真实累计)=100_001；Buy charged==nominal(累计) 契约。
    {
        let config = save.setup.config.clone();
        let purse = crate::session::buy_order_reservation(
            &config,
            crate::money::Money::from_cents(1_000),
            100,
            crate::money::Money::from_cents(99_000),
        )
        .expect("escrow 计算");
        let nominal = crate::runtime::fees::FeeQuote::nominal(
            &config,
            Side::Buy,
            crate::money::Money::from_cents(99_000),
        )
        .expect("名义费用");
        save.runtime_state.live_envelopes.push(SavedLiveEnvelope {
            key: SavedEnvelopeKey {
                account: AccountId(1),
                stock: code,
                order: OrderId(1),
                side: Side::Buy,
            },
            charged: SavedFeeComponents {
                commission: nominal.commission,
                stamp_tax: crate::money::Money::ZERO,
                transfer_fee: nominal.transfer_fee,
            },
            remaining_qty: 100,
            filled_qty: 100,
            filled_value: crate::money::Money::from_cents(99_000),
            limit: crate::money::Money::from_cents(1_000),
            purse,
        });
    }
    let mut session = GameSession::restore(&save).expect("旧簿档恢复");
    session.step().expect("adopt 拍（驱动器构造/种子装载）");
    let saved = session.save().expect("静点存档");
    GameSession::restore(&saved)
        .expect("adopt 静点档必须可恢复（种子 purse=精确 escrow——fault2220 即 purse 口径错）");
}

// OrderId 边界只需要合法发行人；静态工商配置保留真实前史/披露装配，
// 避免为 33 股重复生成与编码域无关的经营交易、借款和固定资产。
fn order_id_boundary_companies(
    setup: &SessionSetup,
) -> crate::company::operations::CompanyOperationsConfig {
    use crate::accounting::{
        AccountingAmount, InventoryItemCode, JournalLine, LedgerAccountId, PostingSide,
    };
    use crate::company::industrial::{industrial_account_chart, IndustrialBooks, IndustrialConfig};
    use crate::company::operations::{
        CompanyOperationsConfig, FlowParams, IndustrialFlowParams, IndustryBooks,
        OperatingCompanyConfig,
    };
    use crate::company::{
        CompanyCatalog, CompanyKind, CompanySpec, CounterpartyId, IndustryId, OperatingBudget,
    };

    let as_of = crate::calendar::CivilDate::from_ymd(setup.start_date.year() - 3, 12, 31)
        .expect("前史账套日期");
    let books = IndustrialBooks::new(IndustrialConfig {
        chart: industrial_account_chart(),
        as_of,
        opening_lines: vec![
            JournalLine {
                account: LedgerAccountId("1002".into()),
                side: PostingSide::Debit,
                amount: AccountingAmount::from_cents(100_000_000),
            },
            JournalLine {
                account: LedgerAccountId("4001".into()),
                side: PostingSide::Credit,
                amount: AccountingAmount::from_cents(100_000_000),
            },
        ],
        opening_inventory: Vec::new(),
        opening_assets: Vec::new(),
        opening_debt: None,
        counterparties: Vec::new(),
        budget: OperatingBudget::new(AccountingAmount::ZERO, Vec::new()).expect("无授信预算"),
        // 与既有工商 Fixture 相同的合成税率；本用例没有经营应税流。
        tax_policy: crate::accounting::TaxPolicy {
            version: 1,
            vat: crate::accounting::VatPolicy {
                output_rate_bp: 1_300,
                input_rate_bp: 1_300,
                deductible_share_bp: 10_000,
            },
            income_tax: crate::accounting::IncomeTaxPolicy {
                rate_bp: 2_500,
                loss_carryforward_years: 5,
            },
        },
    })
    .expect("静态工商账套");
    let companies: Vec<_> = setup
        .stocks
        .iter()
        .map(|stock| OperatingCompanyConfig {
            spec: CompanySpec {
                code: format!("C-{}", stock.code.0),
                name: "虚构静态发行人".into(),
                industry: IndustryId("industrial".into()),
                kind: CompanyKind::Industrial,
                listed_stock: Some(stock.code.clone()),
                issued_shares: stock.total_shares,
                group_parent: None,
            },
            books: IndustryBooks::Industrial(books.clone()),
            flow: FlowParams::Industrial(IndustrialFlowParams {
                customer: CounterpartyId("UNUSED-CUSTOMER".into()),
                supplier: CounterpartyId("UNUSED-SUPPLIER".into()),
                raw_item: InventoryItemCode("RAW".into()),
                finished_item: InventoryItemCode("FG".into()),
                raw_account: LedgerAccountId("1403".into()),
                finished_account: LedgerAccountId("1405".into()),
                base_daily_demand_units: 0,
                unit_price_excl_vat: AccountingAmount::from_cents(100),
                receivable_credit_days: 1,
                raw_replenish_target_units: 0,
                raw_unit_cost_excl_vat: AccountingAmount::from_cents(1),
                daily_production_units: 0,
                daily_conversion_cost: AccountingAmount::ZERO,
                daily_admin_expense: AccountingAmount::ZERO,
                bad_debt_base_bp: 0,
                asset_impairment_fraction_bp: 0,
            }),
        })
        .collect();
    let codes: Vec<_> = companies
        .iter()
        .map(|company| company.spec.code.as_str())
        .collect();
    let catalog = CompanyCatalog::from_codes(&codes).expect("33 家唯一发行人目录");
    let mut shock_params = crate::company::events::ShockParams::current_default_parameters();
    shock_params.market_candidate_bp = 0;
    shock_params.industry_candidate_bp = 0;
    shock_params.company_candidate_bp = 0;
    CompanyOperationsConfig {
        seed: 42,
        shock_params,
        catalog,
        companies,
    }
}

/// Sol 六审 v6 判 B 必修（OrderId 编码域）：33 股局（股序 0..=32）的
/// 合成 id `(stock<<48)|serial` 在第 33 股起超 js_safe wire 域——事件
/// id/存档往返全链红证（next_order_id 夹取只修下界，未修编码域）。
#[test]
fn v6_order_id_encoding_stays_in_wire_domain_beyond_32_stocks() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    // 33 股主板（代码序=输入序，StockId 0..=32）。
    let stocks = (0..33u32)
        .map(|i| StockSpec {
            code: StockCode(format!("600{:03}", i)),
            exchange: StockExchange::Shanghai,
            initial_price: crate::money::Money::from_cents(1_000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: crate::money::Money::from_cents(1),
            total_shares: 1_000_000,
            float_shares: 800_000,
        })
        .collect();
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.stocks = stocks;
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.config.starting_cash = crate::money::Money::from_cents(1_000_000);
    setup.company_operations = Some(order_id_boundary_companies(&setup));
    let mut session = GameSession::new(setup, 42).expect("33 股 fixture 必须有效");
    // 第 33 股（idx 32）玩家限价单——受理事件的 id 即超域编码。
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code: StockId(32),
                side: Side::Buy,
                price: LimitPrice::Fixed(crate::money::Money::from_cents(1_000)),
                qty: 100,
            },
        )
        .expect("入队");
    let events = session.step().expect("步进");
    let json = serde_json::to_value(&events).expect("事件面序列化");
    assert!(!json.to_string().is_empty());
    let save = session.save().expect("存档");
    GameSession::restore(&save).expect("33 股局档往返");
    // 编码域断言（v6 方案 A 修复后）：新合成 `(stock<<32)|serial`
    // 在最大股序（2^21−1）与最大 serial（2^32−1）处仍内含 OrderId
    // 的 js_safe wire 域；旧编码 (32<<48)|1 的超限红证见
    // .tmp/sol-stepframe-red-evidence/13-v6-orderid-red.txt。
    let encoded = serde_json::to_value(OrderId(crate::runtime::group::desk_order_id(
        u16::MAX,
        0xFFFF_FFFF,
    )));
    assert!(
        encoded.is_ok(),
        "新编码域最大 id 须在 wire 域内——{encoded:?}"
    );
}

#[test]
fn lazy_handover_preserves_live_child_in_immediate_save_without_market_tick() {
    let (source, plan_id, code) = live_child_case();
    let before = source.save().unwrap();
    assert!(
        !before.desk_mirrored_resting,
        "必须覆盖真实旧簿而非已有 desk 镜像的正控"
    );
    assert_eq!(before.resting_orders[&code][0].qty, 300);
    let mut session = GameSession::restore(&before).expect("接管前存档必须真实合法");
    assert!(session.runtime_driver.is_none());
    let tick = session.tick();
    let seq = session.seq();
    let day = session.day();
    session.runtime_group_count = 2;
    session.construct_runtime_driver_lazy_for_test().unwrap();
    assert!(
        session.state.markets[&code].resting_orders().is_empty(),
        "接管后旧簿不再保存第二份在途权威"
    );
    {
        let mut driver = session.runtime_driver.as_ref().unwrap().lock().unwrap();
        let source = driver.mirror_source();
        let live = driver.collect_resting_facts_live().unwrap();
        assert_eq!(
            live[code.0 as usize].iter().map(|row| row.qty).sum::<u64>(),
            300
        );
        assert_eq!(driver.mirror_source(), source, "完整静点读取不得推进来源");
    }
    let after = session.save().unwrap();
    assert_eq!(
        after.resting_orders[&code]
            .iter()
            .map(|order| order.qty)
            .sum::<u64>(),
        300,
        "首次接管后立即保存必须保留真实在途余量，不能只有 PlanBook 和 ledger"
    );
    assert!(
        after.desk_mirrored_resting,
        "接管须完成同来源静点 mirror 而非保留旧簿双权威"
    );
    assert_eq!(session.tick(), tick);
    assert_eq!(session.seq(), seq);
    assert_eq!(session.day(), day);
    assert_eq!(
        session
            .runtime_driver
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .world_committed_tick(),
        tick
    );
    assert_eq!(
        after
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_remaining_qty(),
        Some(300)
    );
    for (left, right) in [
        (
            serde_json::to_value(&before.snapshot.accounts).unwrap(),
            serde_json::to_value(&after.snapshot.accounts).unwrap(),
        ),
        (
            serde_json::to_value(&before.runtime_state.live_envelopes).unwrap(),
            serde_json::to_value(&after.runtime_state.live_envelopes).unwrap(),
        ),
        (
            serde_json::to_value(&before.npc_attention).unwrap(),
            serde_json::to_value(&after.npc_attention).unwrap(),
        ),
        (
            serde_json::to_value(&before.belief_books).unwrap(),
            serde_json::to_value(&after.belief_books).unwrap(),
        ),
        (
            serde_json::to_value(&before.history_reads).unwrap(),
            serde_json::to_value(&after.history_reads).unwrap(),
        ),
        (
            serde_json::to_value(&before.information_states).unwrap(),
            serde_json::to_value(&after.information_states).unwrap(),
        ),
        (
            serde_json::to_value(&before.watchlists).unwrap(),
            serde_json::to_value(&after.watchlists).unwrap(),
        ),
        (
            serde_json::to_value(&before.price_memories).unwrap(),
            serde_json::to_value(&after.price_memories).unwrap(),
        ),
        (
            serde_json::to_value(&before.retail_experience).unwrap(),
            serde_json::to_value(&after.retail_experience).unwrap(),
        ),
        (
            serde_json::to_value(&before.personal_trade_confirmations).unwrap(),
            serde_json::to_value(&after.personal_trade_confirmations).unwrap(),
        ),
    ] {
        assert_eq!(
            right, left,
            "静点接管不运行计算、撮合或结算，也不重复登记回执"
        );
    }
    let restored = GameSession::restore(&after).expect("接管后的同点完整存档必须可恢复");
    assert_eq!(
        restored
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_remaining_qty(),
        Some(300)
    );
}

#[test]
fn lazy_handover_revision_exhaustion_preserves_old_authority() {
    let (mut session, _, _) = live_child_case();
    session
        .revision
        .store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
    let before = serde_json::to_value(session.save().unwrap()).unwrap();
    let epoch = session.runtime_authority_epoch;
    let install = session.runtime_mirror_install_sequence;
    let result = session.construct_runtime_driver_lazy_for_test();
    assert!(
        result.is_err(),
        "静点移交必须在构造与旧簿变更前预检实际 revision 写集"
    );
    assert_eq!(session.external_revision(), u64::MAX);
    assert_eq!(session.runtime_authority_epoch, epoch);
    assert_eq!(session.runtime_mirror_install_sequence, install);
    assert!(session.runtime_driver.is_none());
    assert!(session.require_healthy().is_ok());
    assert_eq!(
        serde_json::to_value(session.save().unwrap()).unwrap(),
        before
    );
}

#[test]
fn lazy_handover_preserves_nonzero_tick_and_sequence_without_new_events() {
    let mut session = low_price_session();
    session.step_pipeline_contract().unwrap();
    assert!(session.tick() > 0);
    assert!(session.seq() > 0);
    let (source, plan_id, code) = live_child_case_at_session(session);
    let before = source.save().unwrap();
    let mut session = GameSession::restore(&before).expect("非零进度的旧簿存档必须合法");
    session.construct_runtime_driver_lazy_for_test().unwrap();
    let after = session.save().unwrap();
    assert_eq!(
        after.snapshot.tick, before.snapshot.tick,
        "静点 Full 不偷跑 tick"
    );
    assert_eq!(
        after.snapshot.seq, before.snapshot.seq,
        "静点 Full 不造事件或归零已有 seq"
    );
    assert_eq!(
        after.resting_orders[&code]
            .iter()
            .map(|order| order.qty)
            .sum::<u64>(),
        300,
        "非零进度接管后必须保留真实在途余量"
    );
    assert_eq!(
        after
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_remaining_qty(),
        Some(300)
    );
    assert_eq!(
        serde_json::to_value(&after.runtime_state.live_envelopes).unwrap(),
        serde_json::to_value(&before.runtime_state.live_envelopes).unwrap()
    );
    GameSession::restore(&after).expect("非零进度静点镜像必须可真实恢复");
}

#[test]
fn lazy_handover_install_sequence_exhaustion_preserves_old_authority() {
    let (mut session, _, _) = live_child_case();
    session.runtime_mirror_install_sequence = u64::MAX;
    let before = serde_json::to_value(session.save().unwrap()).unwrap();
    let revision = session.external_revision();
    let epoch = session.runtime_authority_epoch;
    assert!(
        session.construct_runtime_driver_lazy_for_test().is_err(),
        "安装序号耗尽必须在发布接管前拒绝"
    );
    assert_eq!(session.runtime_mirror_install_sequence, u64::MAX);
    assert_eq!(session.runtime_authority_epoch, epoch);
    assert_eq!(session.external_revision(), revision);
    assert!(session.runtime_driver.is_none());
    assert!(session.require_healthy().is_ok());
    assert_eq!(
        serde_json::to_value(session.save().unwrap()).unwrap(),
        before
    );
}

#[test]
fn lazy_handover_authority_epoch_exhaustion_preserves_old_authority() {
    let (mut session, _, _) = live_child_case();
    session.runtime_authority_epoch = u64::MAX;
    let before = serde_json::to_value(session.save().unwrap()).unwrap();
    let revision = session.external_revision();
    let install = session.runtime_mirror_install_sequence;
    assert!(
        session.construct_runtime_driver_lazy_for_test().is_err(),
        "authority epoch 耗尽必须在发布接管前拒绝"
    );
    assert_eq!(session.runtime_authority_epoch, u64::MAX);
    assert_eq!(session.runtime_mirror_install_sequence, install);
    assert_eq!(session.external_revision(), revision);
    assert!(session.runtime_driver.is_none());
    assert!(session.require_healthy().is_ok());
    assert_eq!(
        serde_json::to_value(session.save().unwrap()).unwrap(),
        before
    );
}

#[test]
fn lazy_handover_prepare_failure_preserves_authority_and_can_retry() {
    let (mut session, plan_id, _) = live_child_case();
    let before = serde_json::to_value(session.save().unwrap()).unwrap();
    let revision = session.external_revision();
    let epoch = session.runtime_authority_epoch;
    let install = session.runtime_mirror_install_sequence;
    session.runtime_install_failure = true;
    let error = session
        .construct_runtime_driver_lazy_for_test()
        .unwrap_err();
    assert!(error.to_string().contains("安装失败注入"));
    assert!(session.runtime_driver.is_none());
    assert!(
        session.require_healthy().is_ok(),
        "已回收 prepared workers 后保旧权威可重试"
    );
    assert_eq!(session.runtime_authority_epoch, epoch);
    assert_eq!(session.runtime_mirror_install_sequence, install);
    assert_eq!(session.external_revision(), revision);
    assert_eq!(
        serde_json::to_value(session.save().unwrap()).unwrap(),
        before
    );
    session.runtime_install_failure = false;
    session.construct_runtime_driver_lazy_for_test().unwrap();
    assert_eq!(
        session.external_revision(),
        revision + 1,
        "真实 activation 只有一次 revision 写入"
    );
    let saved = session.save().unwrap();
    let restored = GameSession::restore(&saved).unwrap();
    assert_eq!(
        restored
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_remaining_qty(),
        Some(300)
    );
}

#[test]
fn lazy_handover_rejects_unpreservable_old_order_identity_without_mutation() {
    let old_id = OrderId(7);
    let (mut session, plan_id, _) =
        live_child_case_at_stock(two_stock_low_price_session(), old_id, StockId(1));
    let saved = session.save().unwrap();
    GameSession::restore(&saved).expect("非连续旧委托身份的源存档必须合法");
    let before = serde_json::to_value(&saved).unwrap();
    let revision = session.external_revision();
    let epoch = session.runtime_authority_epoch;
    let install = session.runtime_mirror_install_sequence;
    let error = session
        .construct_runtime_driver_lazy_for_test()
        .unwrap_err();
    assert!(error.to_string().contains("不能保真重编号"));
    assert!(session.require_healthy().is_ok());
    assert!(session.runtime_driver.is_none());
    assert_eq!(session.runtime_authority_epoch, epoch);
    assert_eq!(session.runtime_mirror_install_sequence, install);
    assert_eq!(session.external_revision(), revision);
    assert_eq!(
        session
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_order_id(),
        Some(old_id)
    );
    assert_eq!(
        serde_json::to_value(session.save().unwrap()).unwrap(),
        before
    );
}

#[test]
fn lazy_handover_preserves_sparse_identity_and_consumed_id_floor() {
    let (mut source, plan_id, code) = live_child_case_with_order(low_price_session(), OrderId(7));
    // 已撤/已成交身份也不可再次取号；此上界与在场单及 book seq 独立。
    source.state.next_order_id = 21;
    let before = source.save().unwrap();
    assert_eq!(before.resting_orders[&code][0].seq, 0);
    let mut session = GameSession::restore(&before).unwrap();
    session.construct_runtime_driver_lazy_for_test().unwrap();
    let after = session.save().unwrap();
    assert_eq!(after.resting_orders[&code][0].id, OrderId(7));
    assert_eq!(after.resting_orders[&code][0].qty, 300);
    assert!(after.book_next_sequences[&code] >= 21);
    assert_eq!(
        serde_json::to_value(&after.runtime_state.live_envelopes).unwrap(),
        serde_json::to_value(&before.runtime_state.live_envelopes).unwrap()
    );
    let mut restored = GameSession::restore(&after).unwrap();
    restored.construct_runtime_driver_lazy_for_test().unwrap();
    let again = restored.save().unwrap();
    assert_eq!(again.resting_orders[&code][0].id, OrderId(7));
    assert!(again.book_next_sequences[&code] >= 21);
    assert_eq!(
        restored
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_order_id(),
        Some(OrderId(7))
    );
    assert_eq!(
        restored
            .state
            .plans
            .plan(plan_id)
            .unwrap()
            .active_child_remaining_qty(),
        Some(300)
    );
}

fn two_stock_low_price_session() -> GameSession {
    let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
    setup.stocks[0].initial_price = Money::from_cents(1);
    let mut second = setup.stocks[0].clone();
    second.code = StockCode("600889".to_owned());
    setup.stocks.push(second);
    setup.company_operations = Some(order_id_boundary_companies(&setup));
    setup.config.commission_min = Money::ZERO;
    GameSession::new(setup, 42).unwrap()
}

#[test]
fn lazy_handover_preserves_encoded_runtime_cursor_and_rejects_legacy_overflow() {
    let (authority, _, code) = live_child_case_at_stock(
        two_stock_low_price_session(),
        OrderId((1_u64 << 32) | 7),
        StockId(1),
    );
    let mut save = authority.save().unwrap();
    // 合法 desk 存档使用本地 seq/cursor，next_order_id 则仍是完整 encoded ID。
    save.desk_mirrored_resting = true;
    save.resting_orders.get_mut(&code).unwrap()[0].seq = 7;
    save.book_next_sequences.insert(code, 21);
    let mut restored = GameSession::restore(&save).unwrap();
    restored.construct_runtime_driver_lazy_for_test().unwrap();
    let after = restored.save().unwrap();
    assert_eq!(
        after.resting_orders[&code][0].id,
        OrderId((1_u64 << 32) | 7)
    );
    assert_eq!(after.book_next_sequences[&code], 21);
    GameSession::restore(&after).unwrap();

    let mut exhausted = low_price_session();
    exhausted.state.next_order_id = 1_u64 << 32;
    exhausted.construct_runtime_driver_lazy_for_test().unwrap();
    assert_eq!(
        exhausted.save().unwrap().book_next_sequences[&StockId(0)],
        1_u64 << 32,
        "已耗尽的静点游标不回绕，也不在读取时假造下一笔下单"
    );

    let mut legacy = low_price_session();
    legacy.state.next_order_id = (1_u64 << 32) + 1;
    let before = serde_json::to_value(legacy.save().unwrap()).unwrap();
    let revision = legacy.external_revision();
    let epoch = legacy.runtime_authority_epoch;
    let error = legacy.construct_runtime_driver_lazy_for_test().unwrap_err();
    assert!(error.to_string().contains("旧全局 OrderId 游标"));
    assert!(legacy.require_healthy().is_ok());
    assert!(legacy.runtime_driver.is_none());
    assert_eq!(legacy.external_revision(), revision);
    assert_eq!(legacy.runtime_authority_epoch, epoch);
    assert_eq!(
        serde_json::to_value(legacy.save().unwrap()).unwrap(),
        before
    );

    let mut empty = low_price_session();
    empty.state.next_order_id = 21;
    assert!(empty
        .save()
        .unwrap()
        .resting_orders
        .values()
        .all(Vec::is_empty));
    empty.construct_runtime_driver_lazy_for_test().unwrap();
    assert!(empty
        .save()
        .unwrap()
        .book_next_sequences
        .values()
        .all(|cursor| *cursor >= 21));
}
