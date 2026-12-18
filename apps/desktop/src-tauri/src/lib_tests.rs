use super::{command_builder, parse_generation, SpeedRequest};
use engine::{
    FloatAllocation, GameConfig, HotParams, InstParams, Money, NpcDecisionDiagnostics, NpcSetup,
    RetailParams, SecurityCategory, SessionSetup, StockCode, StockExchange, StockSpec,
    StrategyParams,
};
use serde_json::{json, Value};
include!("../../../../packages/engine/test-support/simple_company.rs");

#[tokio::test]
async fn company_read_ipc_registers_six_queries_and_preserves_typed_rejections() {
    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let mut setup = diagnostic_setup();
    setup.npcs.inst_count = 0;
    setup.stocks[0].float_shares = 0;
    setup.history_len = 1;
    setup.company_system = Some(simple_company_fixture!(engine; ["600101"]));
    setup.dividend_tax_mode = Some(engine::company::CashDividendTaxMode::FlatWithholding);
    setup.flat_withholding_bp = Some(1000);
    setup.par_value_per_share = Some(Money::from_cents(100));
    setup.auto_corporate_foundation = true;
    let session_id = invoke_json(
        &webview,
        "create_session",
        json!({"setup":setup,"seed":"7"}),
    )
    .unwrap();
    for query in [
        json!({"kind":"CompanyPeriodExplanation","data":{"company":0,"period_end":"2029-12-31"}}),
        json!({"kind":"AccountDividendTaxStatus"}),
        json!({"kind":"DividendTaxOutstandingViews"}),
        json!({"kind":"OwnerFlatWithholdingReceipts"}),
        json!({"kind":"CompanyCapabilities","data":{"company":0}}),
        json!({"kind":"OwnerRightsOfferings"}),
    ] {
        let response = invoke_json(
            &webview,
            "company_read_query",
            json!({"sessionId":session_id,"generation":"1","query":query}),
        )
        .unwrap();
        assert_eq!(response["generation"], "1");
        assert_eq!(response["owner"], "0");
        assert_eq!(response["value"]["kind"], query["kind"]);
        println!("COMPANY_READ_TAURI_FIXTURE {response}");
    }
    let error = invoke_json(&webview,"company_read_query",json!({"sessionId":session_id,"generation":"1","query":{"kind":"CompanyPeriodExplanation","data":{"company":0,"period_end":"2030-01-31"}}})).unwrap_err();
    assert_eq!(error["kind"], "Query");
    assert_eq!(error["data"]["kind"], "Company");
    assert_eq!(error["data"]["data"]["classification"], "BusinessCondition");
    assert!(error["data"]["data"]["reason"]
        .as_str()
        .unwrap()
        .contains("尚未结算"));
    println!("COMPANY_READ_TAURI_FAILURE {error}");
    let error = invoke_json(&webview,"company_read_query",json!({"sessionId":session_id,"generation":"999","query":{"kind":"AccountDividendTaxStatus"}})).unwrap_err();
    assert_eq!(error["kind"], "Session");
    invoke_json(&webview, "stop_session", json!({"sessionId":session_id})).unwrap();
}
#[cfg(all(feature = "simulation-diagnostics", debug_assertions))]
use std::time::Duration;
use tauri::{
    ipc::{CallbackFn, InvokeBody},
    test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY},
    webview::InvokeRequest,
    WebviewWindow, WebviewWindowBuilder,
};

pub(super) fn diagnostic_setup() -> SessionSetup {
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
            code: StockCode("600101".to_owned()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1_000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 100_000,
            float_shares: 100_000,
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
                arrival_rate: 0.8,
                order_size_mean: 200,
                chase_prob: 0.4,
            },
            inst: InstParams {
                margin: 0.02,
                order_size: 500,
            },
            hot: HotParams {
                lookback: 3,
                trend_threshold: 0.01,
                order_size: 300,
            },
        },
        ticks_per_day: 30,
        auction_ticks: 0,
        closing_auction_ticks: 0,
        history_len: 20,
        t1_enabled: true,
        float_allocation: FloatAllocation::random(),
        start_date: engine::CivilDate::from_iso("2030-01-01").unwrap(),
        simulation_policy_id: engine::SIMULATION_POLICY_ID.to_owned(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    }
}

fn ipc_request(command: &str, body: Value) -> InvokeRequest {
    InvokeRequest {
        cmd: command.into(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: "http://tauri.localhost".parse().unwrap(),
        body: InvokeBody::Json(body),
        headers: Default::default(),
        invoke_key: INVOKE_KEY.to_owned(),
    }
}

pub(super) fn invoke_json(
    webview: &WebviewWindow<MockRuntime>,
    command: &str,
    body: Value,
) -> Result<Value, Value> {
    get_ipc_response(webview, ipc_request(command, body))
        .map(|response| response.deserialize::<Value>().unwrap())
}

#[tokio::test]
async fn enqueue_ipc_requires_current_canonical_generation() {
    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let mut setup = diagnostic_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-05").unwrap();
    let mut completed = engine::session::protocol::ProtocolSession::new(setup.clone(), 7).unwrap();
    completed.end_civil_day_update().unwrap();
    let stock_id = completed.stock_id("600101").unwrap();
    assert_eq!(completed.stock_catalog().code(stock_id), Some("600101"));
    let slot = completed.save().unwrap();
    let session_id = invoke_json(
        &webview,
        "create_session",
        json!({ "setup": setup, "seed": "7" }),
    )
    .unwrap();
    invoke_json(
        &webview,
        "restore_session",
        json!({ "sessionId": session_id, "generation": "1", "slot": slot }),
    )
    .unwrap();
    let intent = json!({ "PlaceLimit": { "code": stock_id, "side": "Buy", "price": { "Fixed": "1000" }, "qty": 100 } });
    for generation in [
        Some(json!("1")),
        None,
        Some(json!("01")),
        Some(json!(1)),
        Some(json!("18446744073709551616")),
    ] {
        let mut body = json!({ "sessionId": session_id, "intent": intent });
        if let Some(generation) = generation {
            body["generation"] = generation;
        }
        assert!(
            invoke_json(&webview, "enqueue", body).is_err(),
            "旧 generation、缺失或非法 generation 必须在 intake 前拒绝"
        );
    }
    invoke_json(
        &webview,
        "enqueue",
        json!({ "sessionId": session_id, "generation": "2", "intent": intent }),
    )
    .unwrap();
    invoke_json(&webview, "stop_session", json!({ "sessionId": session_id })).unwrap();
}

#[tokio::test]
async fn save_generation_rejects_same_date_seq_edited_assets_after_restore() {
    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let mut setup = diagnostic_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-05").unwrap();
    let mut game = engine::session::protocol::ProtocolSession::new(setup.clone(), 7).unwrap();
    game.end_civil_day_update().unwrap();
    let slot = game.save().unwrap();
    let session_id = invoke_json(
        &webview,
        "create_session",
        json!({ "setup": setup, "seed": "7" }),
    )
    .unwrap();
    invoke_json(
        &webview,
        "restore_session",
        json!({ "sessionId": session_id, "generation": "1", "slot": slot }),
    )
    .unwrap();
    let mut edited = slot.clone();
    let account = edited
        .snapshot
        .accounts
        .get_mut(&engine::AccountId(0))
        .unwrap();
    account.cash = account.cash.add(Money::from_cents(100)).unwrap();
    invoke_json(
        &webview,
        "restore_session",
        json!({ "sessionId": session_id, "generation": "2", "slot": edited }),
    )
    .unwrap();
    for candidate in [
        json!({ "seq": slot.snapshot.seq, "settledDate": "2030-01-05" }),
        Value::Null,
    ] {
        let result = invoke_json(
            &webview,
            "save_session",
            json!({ "sessionId": session_id, "generation": "2", "candidate": candidate }),
        );
        assert!(result.is_err(), "stale save must not expose edited assets");
    }
    let saved = invoke_json(
        &webview,
        "save_session",
        json!({ "sessionId": session_id, "generation": "3" }),
    )
    .unwrap();
    assert_eq!(saved, serde_json::to_value(edited).unwrap());
}

#[test]
fn desktop_speed_protocol_accepts_fixed_and_fastest_json() {
    let fixed: SpeedRequest = serde_json::from_str(r#"{"Fixed":360}"#).unwrap();
    assert!(matches!(fixed, SpeedRequest::Fixed(value) if value == 360.0));
    let fastest: SpeedRequest = serde_json::from_str(r#""Fastest""#).unwrap();
    assert!(matches!(fastest, SpeedRequest::Fastest));
}

#[test]
fn generation_protocol_requires_canonical_lossless_decimal_u64() {
    assert_eq!(parse_generation(u64::MAX.to_string()), Ok(u64::MAX));
    for malformed in ["", "+1", " 1", "01", "1 ", "18446744073709551616"] {
        assert!(
            parse_generation(malformed.to_owned()).is_err(),
            "{malformed}"
        );
    }
}

#[test]
fn release_diagnostics_result_has_no_private_trace_field() {
    let value = serde_json::to_value(NpcDecisionDiagnostics::Unsupported).unwrap();
    assert_eq!(value, json!({ "kind": "unsupported" }));
    assert!(value.get("records").is_none());
}

#[cfg(feature = "host-parity")]
#[tokio::test]
async fn host_parity_ipc_advances_one_closed_civil_day_through_the_actor() {
    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let session_id = invoke_json(
        &webview,
        "create_session",
        json!({ "setup": diagnostic_setup(), "seed": "7" }),
    )
    .unwrap()
    .as_str()
    .unwrap()
    .to_owned();

    let report = invoke_json(
        &webview,
        "host_parity_advance_civil_day",
        json!({ "sessionId": session_id, "generation": "1" }),
    )
    .unwrap();
    let update: engine::session::protocol::CivilUpdate = serde_json::from_value(report).unwrap();
    assert!(update
        .events()
        .any(|event| matches!(event, engine::Event::CivilDateAdvanced { .. })));
}

#[cfg(feature = "host-parity")]
#[tokio::test]
async fn host_parity_ipc_steps_a_normal_market_day_before_civil_settlement() {
    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let mut setup = diagnostic_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
    let session_id = invoke_json(
        &webview,
        "create_session",
        json!({ "setup": setup, "seed": "7" }),
    )
    .unwrap()
    .as_str()
    .unwrap()
    .to_owned();

    for _ in 0..30 {
        assert!(invoke_json(
            &webview,
            "host_parity_step",
            json!({ "sessionId": session_id, "generation": "1" }),
        )
        .is_ok());
    }
    let report = invoke_json(
        &webview,
        "host_parity_advance_civil_day",
        json!({ "sessionId": session_id, "generation": "1" }),
    )
    .unwrap();

    let update: engine::session::protocol::CivilUpdate = serde_json::from_value(report).unwrap();
    assert!(update
        .events()
        .any(|event| matches!(event, engine::Event::CivilDateAdvanced { .. })));
}

#[tokio::test]
async fn diagnostics_ipc_rejects_malformed_account_and_stale_generation_before_returning_data() {
    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let session_id = invoke_json(
        &webview,
        "create_session",
        json!({ "setup": diagnostic_setup(), "seed": "7" }),
    )
    .unwrap()
    .as_str()
    .unwrap()
    .to_owned();

    let malformed = invoke_json(
        &webview,
        "npc_decision_diagnostics",
        json!({ "sessionId": session_id, "generation": "1", "account": "unsafe" }),
    )
    .unwrap_err();
    assert!(malformed.to_string().contains("account"));

    assert_eq!(
        invoke_json(
            &webview,
            "set_speed",
            json!({ "sessionId": session_id, "speed": { "Fixed": 720 } }),
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        invoke_json(
            &webview,
            "resume_session",
            json!({ "sessionId": session_id }),
        ),
        Ok(Value::Null)
    );
    #[cfg(all(feature = "simulation-diagnostics", debug_assertions))]
    {
        let current = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let current = invoke_json(
                    &webview,
                    "npc_decision_diagnostics",
                    json!({ "sessionId": session_id, "generation": "1", "account": 1 }),
                )
                .unwrap();
                if current["value"]["records"]
                    .as_array()
                    .is_some_and(|records| !records.is_empty())
                {
                    break current;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("NPC decision diagnostics did not record an account decision within 2 seconds");
        assert_eq!(current["generation"], "1");
        assert!(current["value"]["records"]
            .as_array()
            .is_some_and(|records| {
                !records.is_empty() && records.len() <= engine::MAX_NPC_DECISION_TRACE_RECORDS
            }));
        let stale = invoke_json(
            &webview,
            "npc_decision_diagnostics",
            json!({ "sessionId": session_id, "generation": "0", "account": 1 }),
        )
        .unwrap_err();
        assert!(stale.to_string().contains("stale session generation 0"));
    }
    #[cfg(not(all(feature = "simulation-diagnostics", debug_assertions)))]
    for generation in ["1", "0"] {
        let disabled = invoke_json(
            &webview,
            "npc_decision_diagnostics",
            json!({ "sessionId": session_id, "generation": generation, "account": 1 }),
        )
        .unwrap_err();
        assert_eq!(
            disabled,
            json!("NPC 决策诊断仅在启用开发诊断的非 release 桌面端可用")
        );
    }

    let stopped = invoke_json(&webview, "stop_session", json!({ "sessionId": session_id }));
    assert_eq!(stopped, Ok(Value::Null));
}

#[test]
fn catalog_ipc_error_keeps_structured_fault_and_existing_string_shape() {
    use crate::{map_baseline_error, BaselineIpcError};
    let leaf = engine::session::CompanyCatalogViewError::UnknownListedStock {
        company: engine::company::CompanyId(7),
    };
    let error =
        crate::actor::BaselineRequestError::Baseline(crate::actor::BaselineError::Catalog(leaf));
    let value = serde_json::to_value(map_baseline_error(
        error,
        "restore",
        "desktop.actor.restore",
    ))
    .unwrap();
    assert_eq!(value["code"], "CATALOG_BASELINE_FAILED");
    assert_eq!(
        value["context"]["fault"],
        serde_json::json!({"code":3019,"context":[7]})
    );
    assert_eq!(
        serde_json::to_value(BaselineIpcError::Existing("旧错误".to_owned())).unwrap(),
        serde_json::json!("旧错误")
    );
}

#[test]
fn intraday_average_commands_validate_wire_and_preserve_wide_turnover() {
    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let input =
        json!({"turnover_cents":"18446744073709551616", "trade_count":1, "volume_shares":10});
    let result = invoke_json(
        &webview,
        "calculate_intraday_average",
        json!({"input":input}),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"turnover_cents":"18446744073709551616", "volume_shares":10})
    );
    let curve = invoke_json(
        &webview,
        "calculate_intraday_average_curve",
        json!({"seriesKey":"a", "samples":[input]}),
    )
    .unwrap();
    assert_eq!(curve, json!({"series_key":"a", "results":[result]}));
    assert!(invoke_json(
        &webview,
        "calculate_intraday_average",
        json!({"input":{"turnover_cents":"01", "trade_count":1, "volume_shares":10}})
    )
    .is_err());
    assert!(invoke_json(
        &webview,
        "calculate_intraday_average",
        json!({"input":{"turnover_cents":"0", "trade_count":1, "volume_shares":0}})
    )
    .is_err());
}

#[tokio::test]
async fn history_query_ipc_checks_generation_and_registers_commands() {
    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let session_id = invoke_json(
        &webview,
        "create_session",
        json!({"setup":diagnostic_setup(),"seed":"7"}),
    )
    .unwrap();
    let mut body = json!({"sessionId":session_id,"generation":"1","query":{"kind":"PersonalTradeConfirmations","data":{"before_receipt":null}}});
    let result = invoke_json(&webview, "host_history_query", body.clone()).unwrap();
    assert_eq!(result["value"], json!([]));
    let mut missing = body.clone();
    missing["query"]["data"] = json!({});
    assert!(invoke_json(&webview, "host_history_query", missing).is_err());
    body["generation"] = json!("999");
    assert!(invoke_json(&webview, "host_history_query", body.clone()).is_err());
    body["generation"] = json!("1");
    body["query"]["data"]["before_receipt"] = json!("01");
    assert!(invoke_json(&webview, "host_history_query", body).is_err());
    invoke_json(&webview, "stop_session", json!({"sessionId":session_id})).unwrap();
}

#[test]
fn committed_baseline_failure_keeps_the_shared_receipt_and_new_generation() {
    let source = engine::session::CompanyCatalogViewError::UnknownListedStock {
        company: engine::company::CompanyId(7),
    };
    let mut failure =
        crate::actor::HostFailure::catalog(&source, "restore", "desktop.actor.restore");
    failure.context.generation = Some("2".into());
    let error =
        crate::actor::BaselineRequestError::Baseline(crate::actor::BaselineError::Committed {
            failure: Box::new(failure),
            replacement: engine::session::replacement::ReplacementPlan::prepare(1)
                .unwrap()
                .receipt(),
            timeline_id: "new-timeline".into(),
        });
    let wire = serde_json::to_value(crate::map_baseline_error(
        error,
        "restore",
        "desktop.actor.restore",
    ))
    .unwrap();
    assert_eq!(
        wire["replacement"],
        serde_json::json!({ "previous_generation": "1", "generation": "2" })
    );
    assert_eq!(wire["failure"]["context"]["generation"], "2");
    assert_eq!(wire["timeline_id"], "new-timeline");
}

#[test]
fn tauri_binary_tick_batch_envelope_roundtrips_with_shared_smg1_codec() {
    use engine::session::protocol::{
        binary::{decode_tick_batch_envelope, decode_tick_timeseries},
        EngineUpdate, TickBatch, TickFrame, TickTimeseriesPayload,
    };
    use engine::{MarketSnap, Money, StockId};
    use native_host::{EngineEventPayload, ObservedUpdate};
    use std::collections::BTreeMap;

    let mut markets = BTreeMap::new();
    markets.insert(
        StockId(1),
        MarketSnap {
            last_price: Money::from_cents(1234),
            last_close: Money::from_cents(1200),
            best_bid: Some(Money::from_cents(1233)),
            best_ask: Some(Money::from_cents(1235)),
            bids: vec![(Money::from_cents(1233), 500)],
            asks: vec![(Money::from_cents(1235), 400)],
        },
    );
    let payload = TickTimeseriesPayload {
        markets,
        active_daily_candles: BTreeMap::new(),
        closed_daily_candles: BTreeMap::new(),
        auction_points: BTreeMap::new(),
        continuous_points: BTreeMap::new(),
    };
    let batch = TickBatch {
        frames: vec![std::sync::Arc::new(TickFrame {
            tick: 7,
            facts: Vec::new(),
            timeseries_payload: payload.clone(),
            seq_from: 10,
            seq_to: 12,
        })],
        runtime_snapshot: None,
        runtime_delta: None,
    };
    let observed = ObservedUpdate {
        observer_lease: 3,
        payload: EngineEventPayload {
            session_id: std::sync::Arc::from("sess-1"),
            timeline_id: std::sync::Arc::from("tl-1"),
            update: EngineUpdate::TickBatch(Box::new(batch)),
        },
        publication_ordinal: 42,
    };

    let bytes = crate::encode_tauri_observed_tick_batch(&observed)
        .expect("encode_tauri_observed_tick_batch 应成功编码")
        .expect("TickBatch 应走二进制信封编码");
    let (meta_json, frame_payloads) =
        decode_tick_batch_envelope(&bytes).expect("SMG1 v1 信封应能无损解码");
    let meta: Value = serde_json::from_slice(&meta_json).expect("元数据应为合法 JSON");
    assert_eq!(meta["observer_lease"], "3");
    assert_eq!(meta["session_id"], "sess-1");
    assert_eq!(meta["timeline_id"], "tl-1");
    assert_eq!(meta["publication_ordinal"], "42");
    assert_eq!(
        meta["update"]["TickBatch"]["frames"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(frame_payloads.len(), 1);
    let decoded = decode_tick_timeseries(&frame_payloads[0]).expect("分时载荷应无损解码");
    assert_eq!(decoded, payload);
}

#[test]
fn tauri_event_sink_channel_routes_tick_batch_as_raw_binary_and_gap_as_json_in_order() {
    use engine::session::protocol::{
        binary::{decode_tick_batch_envelope, KIND_TICK_BATCH_ENVELOPE, MAGIC, VERSION},
        EngineUpdate, TickBatch, TickFrame, TickTimeseriesPayload,
    };
    use native_host::{EngineEventPayload, GapCursor, GapNotice, HostEventSink, ObservedUpdate};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use tauri::ipc::{Channel, InvokeResponseBody};

    let app = command_builder(mock_builder())
        .build(mock_context(noop_assets()))
        .unwrap();
    let received: Arc<Mutex<Vec<InvokeResponseBody>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_log = Arc::clone(&received);
    let channel = Channel::new(move |body: InvokeResponseBody| {
        sink_log.lock().unwrap().push(body);
        Ok(())
    });
    let sink = crate::TauriEventSink::with_channel(app.handle().clone(), channel);

    let batch = TickBatch {
        frames: vec![std::sync::Arc::new(TickFrame {
            tick: 1,
            facts: Vec::new(),
            timeseries_payload: TickTimeseriesPayload {
                markets: BTreeMap::new(),
                active_daily_candles: BTreeMap::new(),
                closed_daily_candles: BTreeMap::new(),
                auction_points: BTreeMap::new(),
                continuous_points: BTreeMap::new(),
            },
            seq_from: 1,
            seq_to: 1,
        })],
        runtime_snapshot: None,
        runtime_delta: None,
    };
    sink.emit_observed_update(ObservedUpdate {
        observer_lease: 1,
        payload: EngineEventPayload {
            session_id: std::sync::Arc::from("s1"),
            timeline_id: std::sync::Arc::from("t1"),
            update: EngineUpdate::TickBatch(Box::new(batch)),
        },
        publication_ordinal: 1,
    })
    .expect("TickBatch 应通过 Channel Raw 成功投递");

    sink.emit_gap(GapNotice {
        session_id: "s1".to_owned(),
        timeline_id: "t1".to_owned(),
        gap: GapCursor {
            through: "2".to_owned(),
        },
        observer_lease: "1".to_owned(),
    })
    .expect("GapNotice 应通过同一 Channel Json 顺序投递");

    let items = received.lock().unwrap();
    assert_eq!(items.len(), 2, "两条消息应按 FIFO 顺序进入同一 Channel");
    match &items[0] {
        InvokeResponseBody::Raw(bytes) => {
            assert_eq!(&bytes[0..4], &MAGIC);
            assert_eq!(bytes[4], VERSION);
            assert_eq!(bytes[5], KIND_TICK_BATCH_ENVELOPE);
            let (meta, payloads) = decode_tick_batch_envelope(bytes).unwrap();
            let v: Value = serde_json::from_slice(&meta).unwrap();
            assert_eq!(v["publication_ordinal"], "1");
            assert_eq!(payloads.len(), 1);
        }
        other => panic!("TickBatch 必须为 InvokeResponseBody::Raw，实际为 {other:?}"),
    }
    match &items[1] {
        InvokeResponseBody::Json(json_str) => {
            let v: Value = serde_json::from_str(json_str).unwrap();
            assert_eq!(v["gap"]["through"], "2");
        }
        other => panic!("GapNotice 必须为 InvokeResponseBody::Json，实际为 {other:?}"),
    }
}
