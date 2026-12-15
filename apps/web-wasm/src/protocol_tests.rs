use crate::session_fixture as fixture;

use super::*;
include!("../../../packages/engine/test-support/simple_company.rs");

#[test]
fn company_read_registry_uses_real_session_owner_and_does_not_mutate_saved_facts() {
    use engine::session::protocol::CompanyReadQuery;
    let mut setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-08").unwrap());
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.history_len = 1;
    setup.stocks[0].float_shares = 0;
    setup.company_system = Some(simple_company_fixture!(engine; ["600101"]));
    setup.dividend_tax_mode = Some(engine::company::CashDividendTaxMode::FlatWithholding);
    setup.flat_withholding_bp = Some(1000);
    setup.par_value_per_share = Some(engine::Money::from_cents(100));
    setup.auto_corporate_foundation = true;
    let mut registry = SessionRegistry::default();
    let handle = registry.create(setup, 7).unwrap();
    registry
        .with_session(handle, |session| {
            let before = serde_json::to_value(session.game().save().unwrap()).unwrap();
            let response =
                query_company_reads(session, CompanyReadQuery::AccountDividendTaxStatus).unwrap();
            let wire = serde_json::to_value(response).unwrap();
            assert_eq!(wire["owner"], "0");
            assert_eq!(wire["value"]["kind"], "AccountDividendTaxStatus");
            assert_eq!(wire["value"]["data"]["stocks"][0]["stock"], "600101");
            for query in [
                CompanyReadQuery::CompanyPeriodExplanation {
                    company: engine::company::CompanyId(0),
                    period_end: engine::CivilDate::from_iso("2029-12-31").unwrap(),
                },
                CompanyReadQuery::DividendTaxOutstandingViews,
                CompanyReadQuery::OwnerFlatWithholdingReceipts,
                CompanyReadQuery::CompanyCapabilities {
                    company: engine::company::CompanyId(0),
                },
                CompanyReadQuery::OwnerRightsOfferings,
            ] {
                let kind = serde_json::to_value(&query).unwrap()["kind"].clone();
                let response =
                    serde_json::to_value(query_company_reads(session, query).unwrap()).unwrap();
                assert_eq!(response["owner"], "0");
                assert_eq!(response["value"]["kind"], kind);
            }
            assert_eq!(
                before,
                serde_json::to_value(session.game().save().unwrap()).unwrap()
            );
        })
        .unwrap();
    registry.remove(handle).unwrap();
    assert!(registry.with_session(handle, |_| ()).is_err());
}

fn ingress_cancel(id: u64) -> Intent {
    Intent::Cancel {
        code: engine::StockId(0),
        id: engine::OrderId(id),
    }
}

#[test]
fn registry_token_producer_and_session_share_receipts_across_threads() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let mut registry = SessionRegistry::default();
    let token = registry.create(setup, 71).unwrap();
    let initial = registry
        .with_session(token, |session| session.game().save())
        .unwrap()
        .unwrap();
    let account_baseline = initial
        .ingress_receipt_cursors
        .next_account_ordinal
        .get(&AccountId(0))
        .copied()
        .unwrap_or(0);
    let stock_code = engine::StockId(0);
    let stock_baseline = initial
        .ingress_receipt_cursors
        .next_stock_ordinal
        .get(&stock_code)
        .copied()
        .unwrap_or(0);
    let producer = ingress_operation(|services| Ok(services[&token].clone())).unwrap();
    std::thread::scope(|scope| {
        scope
            .spawn(|| producer.enqueue_player_intent(AccountId(0), ingress_cancel(11)))
            .join()
            .unwrap()
            .unwrap();
    });
    registry.with_session(token, |session| {
        session.enqueue_player_intent(AccountId(0), ingress_cancel(12)).unwrap();
        let saved = session.game().save().unwrap();
        assert_eq!(saved.pending_player.len(), 2);
        assert_eq!(saved.pending_player[0].owner, AccountId(0));
        assert!(matches!(&saved.pending_player[0].intent, Intent::Cancel { id, .. } if *id == engine::OrderId(11)));
        assert!(matches!(&saved.pending_player[1].intent, Intent::Cancel { id, .. } if *id == engine::OrderId(12)));
        assert_eq!(saved.pending_player[0].account_ordinal, account_baseline);
        assert_eq!(saved.pending_player[1].account_ordinal, account_baseline + 1);
        assert_eq!(saved.pending_player[0].stock_ordinal, stock_baseline);
        assert_eq!(saved.pending_player[1].stock_ordinal, stock_baseline + 1);
        assert_eq!(saved.ingress_receipt_cursors.next_account_ordinal[&AccountId(0)], account_baseline + 2);
        assert_eq!(saved.ingress_receipt_cursors.next_stock_ordinal[&stock_code], stock_baseline + 2);
    }).unwrap();
    registry.remove(token).unwrap();
}

#[test]
fn removed_registry_token_closes_existing_capability_without_allocating_receipts() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let mut registry = SessionRegistry::default();
    let token = registry.create(setup.clone(), 72).unwrap();
    let producer = ingress_operation(|services| Ok(services[&token].clone())).unwrap();
    producer
        .enqueue_player_intent(AccountId(0), ingress_cancel(21))
        .unwrap();
    let checkpoint = registry
        .with_session(token, |session| session.checkpoint())
        .unwrap()
        .unwrap();
    let mut observer = ProtocolSession::new(setup.clone(), 73).unwrap();
    observer
        .rollback(checkpoint)
        .expect("真实 serial 0/0 checkpoint 必须仍可机械恢复");
    let before = observer.game().save().unwrap();
    registry.remove(token).unwrap();
    assert!(registry.with_session(token, |_| ()).is_err());
    assert!(
        ingress_operation(|services| Ok(services.contains_key(&token)))
            .is_ok_and(|present| !present)
    );
    assert!(producer
        .enqueue_player_intent(AccountId(0), ingress_cancel(22))
        .is_err());
    let after = observer.game().save().unwrap();
    assert_eq!(
        serde_json::to_value(&before.pending_player).unwrap(),
        serde_json::to_value(&after.pending_player).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&before.ingress_receipt_cursors).unwrap(),
        serde_json::to_value(&after.ingress_receipt_cursors).unwrap()
    );
    let replacement = registry.create(setup, 74).unwrap();
    assert!(replacement > token);
    assert!(!ingress_operation(|services| Ok(services.contains_key(&token))).unwrap());
    registry.remove(replacement).unwrap();
}

#[test]
fn independent_session_tokens_do_not_share_payloads_or_receipt_cursors() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let mut registry = SessionRegistry::default();
    let first = registry.create(setup.clone(), 75).unwrap();
    let second = registry.create(setup, 76).unwrap();
    let producers =
        ingress_operation(|services| Ok((services[&first].clone(), services[&second].clone())))
            .unwrap();
    std::thread::scope(|scope| {
        let first_task = scope.spawn(|| {
            producers
                .0
                .enqueue_player_intent(AccountId(0), ingress_cancel(31))
        });
        let second_task = scope.spawn(|| {
            producers
                .1
                .enqueue_player_intent(AccountId(0), ingress_cancel(41))
        });
        first_task.join().unwrap().unwrap();
        second_task.join().unwrap().unwrap();
    });
    for (token, expected_id) in [(first, 31), (second, 41)] {
        registry.with_session(token, |session| {
            let saved = session.game().save().unwrap();
            assert_eq!(saved.pending_player.len(), 1);
            assert!(matches!(&saved.pending_player[0].intent, Intent::Cancel { id, .. } if *id == engine::OrderId(expected_id)));
            assert_eq!(saved.pending_player[0].account_ordinal, 0);
            assert_eq!(saved.pending_player[0].stock_ordinal, 0);
        }).unwrap();
        registry.remove(token).unwrap();
    }
}

#[test]
fn removing_another_registry_token_does_not_close_its_owner_ingress() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let mut owner = SessionRegistry::default();
    let mut other = SessionRegistry::default();
    let token = owner.create(setup, 77).unwrap();
    let producer = ingress_operation(|services| Ok(services[&token].clone())).unwrap();
    other.remove(token).unwrap();
    assert!(ingress_operation(|services| Ok(services.contains_key(&token))).unwrap());
    producer
        .enqueue_player_intent(AccountId(0), ingress_cancel(51))
        .unwrap();
    owner
        .with_session(token, |session| {
            let saved = session.game().save().unwrap();
            assert_eq!(saved.pending_player.len(), 1);
            assert_eq!(saved.pending_player[0].account_ordinal, 0);
        })
        .unwrap();
    owner.remove(token).unwrap();
}

#[test]
fn exhausted_handles_never_wrap_to_zero_or_replace_live_sessions() {
    let next = AtomicU32::new(u32::MAX - 1);
    let mut registry = SessionRegistry::default();
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    for seed in [41, 42] {
        let session = ProtocolSession::new(setup.clone(), seed).unwrap();
        assert!(registry.register(session, &next).is_ok());
    }
    let exhausted = ProtocolSession::new(setup, 43).unwrap();
    // fault1301：WASM 会话句柄耗尽。
    assert!(
        matches!(registry.register(exhausted, &next), Err(SessionError::ResourceLimit(fault)) if fault.code == 1301)
    );
    assert_eq!(registry.sessions.len(), 2);
    assert!(!registry.sessions.contains_key(&0));
    assert_eq!(next.load(Ordering::SeqCst), 0);
    assert_eq!(
        registry.sessions[&(u32::MAX - 1)]
            .game()
            .save()
            .unwrap()
            .seed,
        41
    );
    assert_eq!(registry.sessions[&u32::MAX].game().save().unwrap().seed, 42);
    registry.remove(u32::MAX).unwrap();
    assert!(matches!(
        reserve_session_handle(&next),
        Err(SessionError::ResourceLimit(_))
    ));
}

#[test]
fn handle_collision_is_explicit_and_keeps_the_original_session() {
    let mut registry = SessionRegistry::default();
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    registry
        .sessions
        .insert(7, ProtocolSession::new(setup.clone(), 41).unwrap());
    let next = AtomicU32::new(7);
    let duplicate = ProtocolSession::new(setup, 42).unwrap();
    assert!(matches!(
        registry.register(duplicate, &next),
        Err(SessionError::Step(_))
    ));
    assert_eq!(registry.sessions.len(), 1);
    assert_eq!(registry.sessions[&7].game().save().unwrap().seed, 41);
}

#[test]
fn concurrent_reservations_issue_each_final_handle_once_and_then_reject() {
    let next = AtomicU32::new(u32::MAX - 15);
    let results = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    (0..4)
                        .map(|_| reserve_session_handle(&next))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    let issued: std::collections::BTreeSet<_> = results
        .iter()
        .filter_map(|result| result.as_ref().ok().copied())
        .collect();
    assert_eq!(issued.len(), 16);
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 16);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(SessionError::ResourceLimit(_))))
            .count(),
        16
    );
    assert!(!issued.contains(&0));
    assert_eq!(next.load(Ordering::SeqCst), 0);
}

#[test]
fn producer_failure_contains_real_location_and_recovery_details() {
    let error = engine::session::StepFatal::InvariantViolation {
        location: "ReceiptAggregation::validate".into(),
        description: "receipt chain broke".into(),
    };
    let value = serde_json::to_value(HostFailure::step(error)).unwrap();
    assert_eq!(value["where"], "ReceiptAggregation::validate");
    assert_eq!(value["context"]["operation"], "step");
    assert_eq!(value["recoverable"], false);
    assert!(value["recoveryActions"]
        .as_array()
        .is_some_and(|actions| !actions.is_empty()));
    assert!(value["cause"].is_null());
}

#[test]
fn registry_step_returns_one_valid_frame_and_invalid_handle_is_explicit() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let handle = REGISTRY
        .with(|registry| registry.borrow_mut().create(setup, 41))
        .unwrap();

    let update = step_update(handle).unwrap();

    let EngineUpdate::TickBatch(batch) = &update else {
        panic!()
    };
    batch.validate().unwrap();
    assert_eq!(batch.frames.len(), 1);
    assert_eq!(batch.frames[0].tick, 1);
    println!(
        "wasm registry output: {}",
        serde_json::to_string(&update).unwrap()
    );
    drop_session(handle).expect("测试创建的会话应能成功销毁");
    assert_eq!(
        step_update(handle).unwrap_err(),
        StepUpdateError::Operation(format!("invalid session handle: {handle}"))
    );
}

#[test]
fn step_fatal_maps_to_the_structured_host_failure_contract() {
    let fatal = engine::session::StepFatal::InvariantViolation {
        location: "web-wasm.step".into(),
        description: "receipt chain broke".into(),
    };
    let expected_message = "引擎不变量校验失败（原始详情已脱敏）";
    let failure = HostFailure::from(fatal);
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.message, expected_message);
    let value = serde_json::to_value(&failure).unwrap();
    assert_eq!(value["code"], "STEP_FATAL");
    assert_eq!(value["message"], expected_message);
    assert_eq!(value["where"], "web-wasm.step");
    assert_eq!(value["cause"], serde_json::Value::Null);
    assert_eq!(value["context"], serde_json::json!({ "operation": "step" }));
    assert_eq!(value["recoverable"], false);
    assert_eq!(
        value["recoveryActions"],
        serde_json::json!([
            "停止当前会话；重新打开上一份有效日终存档或新局",
            "复制脱敏错误详情反馈"
        ])
    );
}

#[test]
fn session_step_fatal_maps_to_the_structured_host_failure_contract() {
    let fatal = engine::session::StepFatal::InvariantViolation {
        location: "web-wasm.civil_day_ready".into(),
        description: "civil clock invariant broke".into(),
    };
    let expected_message = "引擎不变量校验失败（原始详情已脱敏）";

    let StepUpdateError::Fatal(failure) =
        session_error_to_step_update_error(engine::SessionError::Step(fatal))
    else {
        panic!("expected fatal failure")
    };
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.message, expected_message);
    assert_eq!(failure.r#where, "web-wasm.civil_day_ready");
    assert!(failure.cause.is_none());
}

#[test]
fn civil_settlement_error_maps_to_the_cross_host_failure_code() {
    let error = engine::SessionError::InvalidSave(engine::error::ValidationFault::bare(3012));
    let StepUpdateError::Fatal(failure) = civil_error_to_step_update_error(error) else {
        panic!("expected fatal failure")
    };
    assert_eq!(failure.code, "CIVIL_DAY_SETTLEMENT_FAILED");
    assert_eq!(
        failure.message,
        "日终存档或协议状态校验失败（原始详情已脱敏）"
    );
    assert_eq!(failure.r#where, "session.authority.civil_day");
    assert!(failure.cause.is_none());
}

#[test]
fn registry_retains_complete_closing_history() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let handle = REGISTRY
        .with(|registry| registry.borrow_mut().create(setup, 41))
        .unwrap();
    for _ in 0..fixture::TICKS_PER_DAY {
        step_update(handle).unwrap();
    }
    let EngineUpdate::CivilUpdate(civil) = step_update(handle).unwrap() else {
        panic!("completed trading day must publish CivilUpdate before another tick")
    };

    civil.validate().unwrap();
    assert_eq!(
        civil.refresh.intraday.len(),
        usize::try_from(fixture::TICKS_PER_DAY).unwrap()
    );
    println!(
        "wasm registry civil: {}",
        serde_json::to_string(&EngineUpdate::CivilUpdate(civil)).unwrap()
    );
    let EngineUpdate::TickBatch(next) = step_update(handle).unwrap() else {
        panic!("CivilUpdate must be published exactly once before stepping resumes")
    };
    assert_eq!(next.frames[0].tick, fixture::TICKS_PER_DAY + 1);
    drop_session(handle).expect("测试创建的会话应能成功销毁");
}
#[test]
fn producer_failure_preserves_real_source_chain_without_private_state() {
    let error =
        engine::SessionError::Closing(engine::accounting::closing::ClosingError::Accounting(
            engine::accounting::AccountingError::AmountOverflow {
                op: "add",
                detail: "token=private-secret account cash=987654321".into(),
            },
        ));
    let value = serde_json::to_value(HostFailure::civil(error)).unwrap();
    assert_eq!(value["code"], "CIVIL_DAY_SETTLEMENT_FAILED");
    assert!(value["cause"].is_object());
    assert!(value["cause"]["cause"].is_object());
    assert!(value["cause"]["cause"]["cause"].is_null());
    let encoded = value.to_string();
    assert!(!encoded.contains("private-secret"));
    assert!(!encoded.contains("987654321"));
    assert!(!encoded.contains("recovery_actions"));
}
#[test]
fn producer_failure_redacts_real_bare_amount_overflow_operands() {
    let private_operand = 2_718_281_828_459_045_235_i128;
    let unknown = std::io::Error::other(private_operand.to_string());
    assert_eq!(
        failure_description(&unknown),
        ("ERROR_DETAILS_REDACTED", "原始错误类型未识别，详情未公开")
    );
    assert!(failure_cause(&unknown).is_none());
    let overflow = engine::accounting::AccountingAmount::MAX
        .add(engine::accounting::AccountingAmount::from_cents(
            private_operand,
        ))
        .unwrap_err();
    let engine::accounting::AccountingError::AmountOverflow { ref detail, .. } = overflow else {
        panic!("fixture must produce a real amount overflow")
    };
    assert_eq!(detail, &format!("{} + {private_operand}", i128::MAX));
    let error = engine::SessionError::Closing(
        engine::accounting::closing::ClosingError::Accounting(overflow),
    );
    let value = serde_json::to_value(HostFailure::civil(error)).unwrap();
    println!("A08_BARE_AMOUNT_FAILURE={value}");
    let encoded = value.to_string();
    assert!(
        !encoded.contains(&private_operand.to_string()),
        "bare private operand leaked"
    );
    assert!(
        !encoded.contains(&i128::MAX.to_string()),
        "bare private operand leaked"
    );
    assert_eq!(value["cause"]["code"], "CLOSING_ACCOUNTING_FAILED");
    assert_eq!(
        value["cause"]["cause"]["code"],
        "ACCOUNTING_AMOUNT_OVERFLOW"
    );
    assert_eq!(
        value["cause"]["cause"]["message"],
        "公司会计金额运算溢出（操作数已脱敏）"
    );
    assert!(value["cause"]["cause"]["cause"].is_null());
}

#[test]
fn registry_owns_independent_handles_and_failed_construction_does_not_register() {
    let mut registry = SessionRegistry::default();
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let first = registry.create(setup.clone(), 41).unwrap();
    let second = registry.create(setup.clone(), 42).unwrap();
    assert_ne!(first, second);
    registry.step_update(first).unwrap();
    assert_eq!(
        registry
            .with_session(first, |session| session.tick())
            .unwrap(),
        1
    );
    assert_eq!(
        registry
            .with_session(second, |session| session.tick())
            .unwrap(),
        0
    );
    let count = registry.sessions.len();
    let mut invalid = setup;
    invalid.stocks.clear();
    assert!(registry.create(invalid, 43).is_err());
    assert_eq!(registry.sessions.len(), count);
    registry.remove(u32::MAX).unwrap();
    assert_eq!(registry.sessions.len(), count);
    registry.remove(first).unwrap();
    assert!(registry.with_session(first, |_| ()).is_err());
    assert!(registry.step_update(first).is_err());
    assert_eq!(
        registry
            .with_session(second, |session| session.tick())
            .unwrap(),
        0
    );
}

#[test]
fn registry_restore_failure_preserves_existing_session_and_civil_barrier() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-05").unwrap());
    let mut settled = ProtocolSession::new(setup.clone(), 41).unwrap();
    settled.end_civil_day_update().unwrap();
    let slot = settled.save().unwrap();
    let mut registry = SessionRegistry::default();
    let original = registry.create(setup, 42).unwrap();
    let restored = registry.restore(&slot).unwrap();
    let count = registry.sessions.len();
    let mut invalid = slot.clone();
    let code = engine::StockId(0);
    invalid
        .ingress_receipt_cursors
        .next_account_ordinal
        .insert(AccountId(0), 1);
    invalid
        .ingress_receipt_cursors
        .next_stock_ordinal
        .insert(code, 1);
    invalid.pending_player.push(engine::ReceiptBearingIntent {
        owner: AccountId(0),
        intent: Intent::Cancel {
            code,
            id: engine::OrderId(1),
        },
        account_ordinal: 0,
        stock_ordinal: 0,
    });
    assert!(registry.restore(&invalid).is_err());
    assert_eq!(registry.sessions.len(), count);
    assert_eq!(
        registry
            .with_session(original, |session| session.civil_date())
            .unwrap()
            .to_iso(),
        "2030-01-05"
    );
    let EngineUpdate::CivilUpdate(civil) = registry.step_update(restored).unwrap() else {
        panic!("恢复的周日应先发布 CivilUpdate")
    };
    assert_eq!(civil.tick, slot.snapshot.tick);
    assert_eq!(
        registry
            .with_session(restored, |session| session.civil_date())
            .unwrap()
            .to_iso(),
        "2030-01-07"
    );
}

/// W3 四面板出数验证：驱动真实会话成交，经 ProtocolSession 委托调 B2 四查询
/// 面（wasm 绑定的引擎侧全路径——宿主 JsValue 胶水在 wasm 目标，serde wire
/// 形态与本测试的 JSON 逐位一致），并打印 wire JSON 供 web 归一层测试对照。
#[test]
fn w3_query_surfaces_return_real_traded_data() {
    let mut setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    // 用偏重持仓的开局验证玩家买入。现金充足时，NPC 的买盘可能即时吃完卖单。
    setup.npcs.retail_cash_median = engine::Money::from_cents(1_000_000);
    let handle = REGISTRY
        .with(|registry| registry.borrow_mut().create(setup, 57))
        .unwrap();

    // 真实成交路径：养出 NPC 挂盘后按实时卖一价下买单（笼子内且确定跨价）；
    // 意图在下一拍路由，其间簿可能漂移导致笼子参照价变化被拒——被拒即重读
    // 重下（上限 12 轮），成交由真实跨价达成（非测试注单）。
    let mut player_traded = false;
    let mut any_trade = false;
    let mut event_counts: std::collections::BTreeMap<String, usize> = Default::default();
    'attempts: for _attempt in 0..12 {
        // 先推进数拍养出稳定卖盘。
        let mut ask_now = None;
        for _ in 0..40 {
            let update = step_update(handle).unwrap();
            if !matches!(&update, EngineUpdate::TickBatch(_)) {
                continue;
            }
            ask_now = REGISTRY
                .with(|registry| {
                    registry.borrow_mut().with_session(handle, |session| {
                        let snapshot = session.game().snapshot();
                        snapshot
                            .markets
                            .get(&engine::StockId(0))
                            .and_then(|market| market.best_ask)
                    })
                })
                .unwrap();
            if ask_now.is_some() {
                break;
            }
        }
        let ask = ask_now.expect("活跃 NPC 盘必须在数十拍内出现卖一");
        println!("w3 attempt buy at ask={}", ask.cents());
        REGISTRY
            .with(|registry| {
                registry.borrow_mut().with_session(handle, |session| {
                    session
                        .enqueue_player_intent(
                            AccountId(0),
                            Intent::PlaceLimit {
                                code: engine::StockId(0),
                                side: engine::orderbook::Side::Buy,
                                price: engine::LimitPrice::Fixed(ask),
                                qty: 100,
                            },
                        )
                        .unwrap()
                })
            })
            .unwrap();
        // 推进至多 30 拍观察成交/拒绝。
        for _ in 0..30 {
            let update = step_update(handle).unwrap();
            let EngineUpdate::TickBatch(batch) = &update else {
                continue;
            };
            let mut rejected = false;
            for frame in &batch.frames {
                for event in frame.events() {
                    *event_counts.entry(event_name(event)).or_default() += 1;
                    if let engine::Event::IntentRejected { reason, .. } = event {
                        println!("w3 debug reject reason: {:?}", reason);
                        rejected = true;
                    }
                    if matches!(event, engine::Event::Trade { .. }) {
                        any_trade = true;
                    }
                    if matches!(
                        event,
                        engine::Event::Trade {
                            maker: AccountId(0),
                            ..
                        } | engine::Event::Trade {
                            taker: AccountId(0),
                            ..
                        }
                    ) {
                        player_traded = true;
                    }
                }
            }
            if player_traded {
                break 'attempts;
            }
            if rejected {
                continue 'attempts;
            }
        }
    }
    println!("w3 debug event counts: {:?}", event_counts);
    assert!(any_trade, "活跃 NPC 盘必须有真实成交（分钟桶数据源）");
    assert!(player_traded, "玩家对手价买单必须成交（真实跨价）");

    // 面板一：当日分钟K（G2 实时视图）——真实 bars 非空。
    let current = REGISTRY
        .with(|registry| {
            registry.borrow_mut().with_session(handle, |session| {
                session
                    .query_current_minute_history_for(
                        AccountId(0),
                        &engine::session::CurrentMinuteHistoryRequest {
                            stock: engine::StockId(0),
                        },
                    )
                    .unwrap()
            })
        })
        .unwrap();
    assert!(current.trading, "开市日 trading=true");
    assert!(!current.bars.is_empty(), "当日分钟桶必须含真实成交");
    println!(
        "w3 current_minute_history wire: {}",
        serde_json::to_string(&current).unwrap()
    );

    // 面板二/三：本人交割单游标分页（G5）与个人历史（G6）——双腿费用真实落账。
    let confirmations = REGISTRY
        .with(|registry| {
            registry.borrow_mut().with_session(handle, |session| {
                session.personal_trade_confirmations_page(AccountId(0), None)
            })
        })
        .unwrap();
    assert!(!confirmations.is_empty(), "玩家成交必有买腿 receipt");
    println!(
        "w3 personal_trade_confirmations wire: {}",
        serde_json::to_string(&confirmations).unwrap()
    );
    let history = REGISTRY
        .with(|registry| {
            registry.borrow_mut().with_session(handle, |session| {
                session
                    .query_personal_trade_history(
                        AccountId(0),
                        engine::session::PersonalTradeHistoryRequest {
                            date_from: engine::CivilDate::from_iso("2030-01-02").unwrap(),
                            date_to: engine::CivilDate::from_iso("2030-01-02").unwrap(),
                            stock: None,
                            side: None,
                            before_receipt: None,
                            as_of_receipt: None,
                            page_size: 100,
                        },
                    )
                    .unwrap()
            })
        })
        .unwrap();
    assert!(!history.confirmations.is_empty(), "分页查询同源出数");
    assert_eq!(
        history.confirmations.first().unwrap().receipt_id,
        confirmations.first().unwrap().receipt_id,
        "两个面板应从同一笔最新成交开始"
    );
    println!(
        "w3 personal_trade_history wire: {}",
        serde_json::to_string(&history).unwrap()
    );

    // 日结后面板四：保留历史（G8）——已结束日 Traded + 日 K。
    for _ in 0..130 {
        if let EngineUpdate::CivilUpdate(_) = step_update(handle).unwrap() {
            break;
        }
    }
    let page = REGISTRY
        .with(|registry| {
            registry.borrow_mut().with_session(handle, |session| {
                session
                    .query_market_history_for(
                        AccountId(0),
                        &engine::session::MarketHistoryRequest {
                            stock: engine::StockId(0),
                            date_from: engine::CivilDate::from_iso("2030-01-02").unwrap(),
                            date_to: engine::CivilDate::from_iso("2030-01-02").unwrap(),
                            after: None,
                            page_size: 7,
                        },
                    )
                    .unwrap()
            })
        })
        .unwrap();
    assert_eq!(page.entries.len(), 1, "单日范围单条目");
    assert_eq!(
        page.entries[0].availability,
        engine::session::MarketHistoryAvailability::Traded,
        "已结算开市日=Traded"
    );
    assert!(page.entries[0].bars.is_empty(), "已结束日不保留分钟桶");
    assert!(page.entries[0].daily_candle.as_ref().unwrap().volume > 0);
    println!(
        "w3 market_history wire: {}",
        serde_json::to_string(&page).unwrap()
    );

    drop_session(handle).unwrap();
}

/// 事件形态名（诊断计数用）。
fn event_name(event: &engine::Event) -> String {
    match event {
        engine::Event::Trade { .. } => "Trade".into(),
        engine::Event::OrderAccepted { .. } => "OrderAccepted".into(),
        engine::Event::IntentRejected { .. } => "IntentRejected".into(),
        engine::Event::PriceTick { .. } => "PriceTick".into(),
        engine::Event::OrderCanceled { .. } => "OrderCanceled".into(),
        engine::Event::AuctionCompleted { .. } => "AuctionCompleted".into(),
        _ => "Other".into(),
    }
}
#[test]
fn catalog_failure_closes_actual_shared_ingress_capability() {
    let mut setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.history_len = 1;
    let session = ProtocolSession::new(setup, 71).unwrap();
    let ingress = session.shared_ingress();
    let error = engine::session::CompanyCatalogViewError::UnknownListedStock {
        company: engine::company::CompanyId(7),
    };
    let failure = finish_company_catalog(&session, Err(error)).unwrap_err();
    assert_eq!(
        failure.context.fault,
        Some(engine::ValidationFault::new(3019, vec![7]))
    );
    assert!(ingress
        .enqueue_player_intent(AccountId(0), ingress_cancel(1))
        .is_err());
}

#[test]
fn registry_baseline_catalogs_are_from_the_same_actual_session() {
    let mut setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.history_len = 1;
    let mut registry = SessionRegistry::default();
    let handle = registry.create(setup, 71).unwrap();
    registry
        .with_session(handle, |session| {
            let stocks = session.stock_catalog_view();
            let companies = session.company_catalog_view().unwrap();
            let snapshot = session.snapshot();
            assert_eq!(stocks.len(), snapshot.markets.len());
            assert_eq!(
                companies
                    .iter()
                    .filter_map(|entry| entry.listed_stock)
                    .collect::<Vec<_>>(),
                stocks.iter().map(|entry| entry.id).collect::<Vec<_>>()
            );
            assert_eq!(stocks[0].code, "600101");
        })
        .unwrap();
    registry.remove(handle).unwrap();
}

#[test]
fn target_day_not_ready_uses_the_actual_session_error_conversion() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let game = ProtocolSession::new(setup, 41).unwrap();
    let error = game.save_current_day(game.civil_date()).unwrap_err();
    assert!(
        matches!(&error, SessionError::InvalidSave(fault) if fault.code == 3018 && fault.context.is_empty())
    );
    assert_eq!(
        failure_description(&error),
        (
            "SAVE_TARGET_DAY_NOT_READY",
            "目标自然日尚未完成日终，当前日存档不可用（原始详情已脱敏）"
        )
    );
    assert_eq!(
        session_error_to_step_update_error(error),
        StepUpdateError::Operation(
            "SAVE_TARGET_DAY_NOT_READY: 目标自然日尚未完成日终，当前日存档不可用（原始详情已脱敏）"
                .into()
        )
    );
    for code in [3015, 3016, 3017] {
        let error = SessionError::InvalidSave(engine::ValidationFault::bare(code));
        let message = error.to_string();
        assert_eq!(
            session_error_to_step_update_error(error),
            StepUpdateError::Operation(message)
        );
    }
}

#[test]
fn prepared_replacement_fence_closes_old_producer_before_archive_retirement() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let mut registry = SessionRegistry::default();
    let previous = registry.create(setup.clone(), 701).unwrap();
    let candidate = registry.create(setup, 702).unwrap();
    let producer = ingress_operation(|services| Ok(services[&previous].clone())).unwrap();
    assert!(registry.fence_replacement(previous, candidate, 1).is_err());
    producer
        .enqueue_player_intent(AccountId(0), ingress_cancel(1))
        .unwrap();
    registry.prepared_replacements.insert(
        candidate,
        engine::session::replacement::ReplacementPlan::prepare(1).unwrap(),
    );
    registry.fence_replacement(previous, candidate, 1).unwrap();
    assert!(producer
        .enqueue_player_intent(AccountId(0), ingress_cancel(2))
        .is_err());
    assert!(!ingress_operation(|services| Ok(services.contains_key(&previous))).unwrap());
    assert_eq!(registry.generations.get(&previous), Some(&1));
    assert!(registry.sessions.contains_key(&previous));
    registry.remove(previous).unwrap();
    registry.remove(candidate).unwrap();
}
