//! 桌面会话、时钟与归档集成用例。
use super::{GenerationResponse, SessionManager};
use engine::session::runner::fixed_tick_duration as fixed_tick_interval;
use engine::{
    AccountId, DailyCandle, DailyTradeStats, Event, FloatAllocation, GameConfig, HotParams,
    InstParams, Money, NpcDecisionDiagnostics, NpcSetup, RetailParams, SecurityCategory,
    SessionSetup, StockCode, StockExchange, StockSpec, StrategyParams,
};
use libos::native_async;
use std::collections::{HashMap, HashSet};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

const UI_PUBLISH_INTERVAL: Duration = Duration::from_millis(16);

fn take_publish_batch<T>(
    pending: &mut Vec<T>,
    incoming: Vec<T>,
    elapsed: Duration,
) -> Option<Vec<T>> {
    pending.extend(incoming);
    (elapsed >= UI_PUBLISH_INTERVAL && !pending.is_empty()).then(|| std::mem::take(pending))
}

fn compact_fastest_events(
    events: Vec<engine::Event>,
    ticks_per_day: u64,
    auction_ticks: u64,
) -> Vec<engine::Event> {
    if events.is_empty() {
        return events;
    }
    let mut keep = HashSet::new();
    let mut trade_indices = Vec::new();
    let mut active_minute_ticks: HashMap<(engine::StockId, u64), usize> = HashMap::new();
    let mut auction_slot_ticks: HashMap<(engine::StockId, u64), usize> = HashMap::new();
    let safe_ticks_per_day = ticks_per_day.max(1);

    for (index, event) in events.iter().enumerate() {
        match event {
            engine::Event::DayBoundary { .. } => {
                keep.insert(index);
                active_minute_ticks.clear();
                auction_slot_ticks.clear();
            }
            engine::Event::AuctionTick { tick, code, .. } => {
                let day_tick = (tick.saturating_sub(1)) % safe_ticks_per_day;
                auction_slot_ticks.insert((*code, day_tick / 6), index);
            }
            engine::Event::PriceTick { tick, code, .. } => {
                let day_tick = (tick.saturating_sub(1)) % safe_ticks_per_day;
                active_minute_ticks
                    .insert((*code, day_tick.saturating_sub(auction_ticks) / 60), index);
            }
            engine::Event::Trade { .. } => trade_indices.push(index),
            _ => {
                keep.insert(index);
            }
        }
    }
    for index in trade_indices.into_iter().rev().take(100) {
        keep.insert(index);
    }
    keep.extend(active_minute_ticks.into_values());
    keep.extend(auction_slot_ticks.into_values());

    events
        .into_iter()
        .enumerate()
        .filter_map(|(index, event)| keep.contains(&index).then_some(event))
        .collect()
}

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

#[test]
fn stale_diagnostics_generation_does_not_invoke_private_reader() {
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reads);

    let result = GenerationResponse::read(0, 1, move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(NpcDecisionDiagnostics::Unsupported)
    });

    assert!(result.is_err());
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_committed_day_is_durable_without_frontend_observation() {
    let sink = crate::MemoryEventSink::new();
    let database = native_store::NativeDatabase::open_in_memory().unwrap();
    let manager = SessionManager::default();
    manager.initialize_archive(database.clone()).unwrap();
    let mut setup = diagnostic_setup();
    let day = engine::CivilDate::from_iso("2030-01-02").unwrap();
    setup.start_date = day;
    let id = manager.new_session(setup, 7, sink.clone()).await.unwrap();
    let desktop = manager.lookup(&id).await.unwrap();
    desktop
        .set_pause_preferences(engine::session::protocol::PausePreferences {
            pause_after_close: true,
            pause_before_open: false,
        })
        .await
        .unwrap();
    desktop.set_speed(f64::INFINITY).await.unwrap();
    desktop.set_running(true).await.unwrap();
    // 无事件监听者/前端 ACK，只从独立归档 FIFO 读取真正已提交的槽。
    let first = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(saved) = desktop.read_quick_archive().await.unwrap() {
                break saved;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("桌面归档未提交");
    assert_eq!(first.civil_clock.settled_through, Some(day));
    assert!(first
        .snapshot
        .daily_candles
        .values()
        .flatten()
        .any(|candle| candle.trade_stats.is_some()));
    assert!(first.market_minute_bars.values().all(Vec::is_empty));

    assert_eq!(
        desktop.restore(1, first.clone()).await.unwrap().generation,
        "2"
    );
    manager.remove(&id).await.unwrap().shutdown().await.unwrap();
    let startup = manager.read_startup_archive().await.unwrap().unwrap();
    assert_eq!(startup.snapshot.seq, first.snapshot.seq);
    assert_eq!(startup.snapshot.daily_candles, first.snapshot.daily_candles);
    assert!(manager.has_startup_archive().await.unwrap());
    manager.delete_startup_archive().await.unwrap();
    assert!(!manager.has_startup_archive().await.unwrap());
    assert!(manager.read_startup_archive().await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_storage_read_does_not_hold_authority() {
    let sink = crate::MemoryEventSink::new();
    let database = native_store::NativeDatabase::open_in_memory().unwrap();
    let manager = SessionManager::default();
    manager.initialize_archive(database.clone()).unwrap();
    let id = manager
        .new_session(diagnostic_setup(), 7, sink.clone())
        .await
        .unwrap();
    let desktop = manager.lookup(&id).await.unwrap();
    let (entered, locked) = libos::native_async::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let busy = native_async::spawn_blocking(move || {
        database.with_connection(|_| {
            let _ = entered.send(());
            let _ = blocked.recv_timeout(Duration::from_secs(2));
            Ok(())
        })
    });
    locked.await.unwrap();
    // 先向同一个 authority FIFO 发读档，再验证后续命令无需等待 SQLite。
    let (reply, mut received) = libos::native_async::oneshot::channel();
    desktop
        .cmd_tx
        .send(super::SessionCommand::ReadQuickArchive { reply })
        .ok()
        .unwrap();
    tokio::time::timeout(Duration::from_millis(500), desktop.speed_metrics())
        .await
        .expect("SQLite 查询阻塞了市场任务")
        .unwrap();
    assert!(matches!(
        received.try_recv(),
        Err(libos::native_async::oneshot::error::TryRecvError::Empty)
    ));
    release.send(()).unwrap();
    busy.await.unwrap().unwrap();
    assert!(received.await.unwrap().unwrap().is_none());
    manager.remove(&id).await.unwrap().shutdown().await.unwrap();
}

#[tokio::test]
async fn diagnostics_reject_stale_generation_without_private_records() {
    let sink = crate::MemoryEventSink::new();
    let manager = SessionManager::default();
    let session_id = manager
        .new_session(diagnostic_setup(), 7, sink.clone())
        .await
        .unwrap();
    let handles = manager.lookup(&session_id).await.unwrap();

    let result = handles.npc_decision_diagnostics(0, AccountId(1)).await;

    assert!(result.is_err());
    let message = result.unwrap_err().to_string();
    assert!(message.contains("stale session generation 0"), "{message}");
    assert!(message.contains("fault[1310] [0, 1]"), "{message}");
}

#[tokio::test]
async fn initial_allocation_queries_actual_npc_holdings_before_start() {
    let sink = crate::MemoryEventSink::new();
    let manager = SessionManager::default();
    let session_id = manager
        .new_session(diagnostic_setup(), 7, sink.clone())
        .await
        .unwrap();
    let handles = manager.lookup(&session_id).await.unwrap();
    assert!(handles.initial_allocation(0).await.is_err());
    let allocation = handles.initial_allocation(1).await.unwrap();
    assert_eq!(allocation.generation, "1");
    assert_eq!(allocation.value.stocks[0].categories[1].shares, 100_000);
    assert_eq!(allocation.value.stocks[0].categories[1].zero_holders, 0);
    assert_eq!(allocation.value.stocks[0].unallocated_shares, 0);
    assert_eq!(
        handles.initial_allocation(1).await.unwrap().value,
        allocation.value
    );
    handles.shutdown().await.unwrap();
    manager.remove(&session_id).await.unwrap();
}

#[tokio::test]
#[cfg(not(feature = "simulation-diagnostics"))]
async fn release_diagnostics_returns_unsupported_without_records() {
    let sink = crate::MemoryEventSink::new();
    let manager = SessionManager::default();
    let session_id = manager
        .new_session(diagnostic_setup(), 7, sink.clone())
        .await
        .unwrap();
    let handles = manager.lookup(&session_id).await.unwrap();

    let response = handles
        .npc_decision_diagnostics(1, AccountId(1))
        .await
        .unwrap();

    assert_eq!(response.value, NpcDecisionDiagnostics::Unsupported);
    assert!(serde_json::to_value(response.value)
        .unwrap()
        .get("records")
        .is_none());
}

#[tokio::test]
#[cfg(feature = "simulation-diagnostics")]
async fn feature_diagnostics_returns_supported_records_for_current_generation() {
    let sink = crate::MemoryEventSink::new();
    let manager = SessionManager::default();
    let session_id = manager
        .new_session(diagnostic_setup(), 7, sink.clone())
        .await
        .unwrap();
    let handles = manager.lookup(&session_id).await.unwrap();

    let response = handles
        .npc_decision_diagnostics(1, AccountId(1))
        .await
        .unwrap();

    assert!(
        matches!(response.value, NpcDecisionDiagnostics::Supported { records } if records.is_empty())
    );
}

#[test]
fn desktop_wake_plan_uses_market_period_not_ipc_publish_interval() {
    use engine::session::runner::WakePlan;
    let mut pacing = super::DesktopPacing::new(1_000, 0, native_async::now());
    assert!(matches!(pacing.cadence.wake_plan(), WakePlan::Idle));
    pacing.apply_speed(180.0, 0, native_async::now()).unwrap();
    let before = libos::native_async::now();
    pacing.set_running(true, 0, native_async::now());
    let after = libos::native_async::now();
    let WakePlan::At(deadline) = pacing.cadence.wake_plan() else {
        panic!("fixed pace 须给出下次市场 deadline");
    };
    let period = fixed_tick_interval(1000, 180.0);
    assert!(deadline >= before + period && deadline <= after + period);
    pacing
        .apply_speed(f64::INFINITY, 0, native_async::now())
        .unwrap();
    assert!(matches!(pacing.cadence.wake_plan(), WakePlan::Immediate));
}

#[test]
fn fixed_speed_intervals_keep_fractional_milliseconds() {
    assert_eq!(fixed_tick_interval(1000, 60.0).as_nanos(), 16_666_667);
    assert_eq!(fixed_tick_interval(1000, 180.0).as_nanos(), 5_555_556);
    assert_eq!(fixed_tick_interval(1000, 720.0).as_nanos(), 1_388_889);
}

#[test]
fn fixed_high_speed_ticks_cross_ipc_as_one_sixteen_ms_batch() {
    let mut pending = Vec::new();
    for tick in 1..=11 {
        assert_eq!(
            take_publish_batch(&mut pending, vec![tick], Duration::from_millis(15)),
            None
        );
    }
    assert_eq!(
        take_publish_batch(&mut pending, vec![12], Duration::from_millis(16)),
        Some((1..=12).collect())
    );
    assert!(pending.is_empty());
}

#[test]
fn fastest_compaction_keeps_boundaries_and_latest_tick_per_minute() {
    let price_tick = |seq, tick| Event::PriceTick {
        seq,
        tick,
        code: engine::StockId(0),
        last_price: Money::from_cents(1_000_000_000),
        daily_candle: DailyCandle {
            time: 0,
            open: Money::from_cents(1_000_000_000),
            high: Money::from_cents(1_000_000_000),
            low: Money::from_cents(1_000_000_000),
            close: Money::from_cents(1_000_000_000),
            volume: 9_007_200,
            trade_stats: Some(DailyTradeStats {
                turnover_cents: 9_007_200_000_000_000,
                trade_count: 7,
            }),
        },
        bids: Vec::new(),
        asks: Vec::new(),
    };
    let boundary = Event::DayBoundary {
        seq: 3,
        day: 1,
        closed_daily_candles: Default::default(),
    };
    let compacted = compact_fastest_events(
        vec![
            price_tick(1, 1),
            price_tick(2, 59),
            boundary,
            price_tick(4, 61),
        ],
        14_400,
        0,
    );
    assert_eq!(compacted.len(), 2);
    assert!(matches!(compacted[0], Event::DayBoundary { seq: 3, .. }));
    let Event::PriceTick { daily_candle, .. } = &compacted[1] else {
        panic!("最后一个压缩事件应为 PriceTick");
    };
    let stats = daily_candle
        .trade_stats
        .as_ref()
        .expect("桌面 IPC 压缩必须保留累计成交统计");
    assert_eq!(stats.turnover_cents, 9_007_200_000_000_000);
    assert_eq!(stats.trade_count, 7);
    let json = serde_json::to_value(&compacted[1]).unwrap();
    assert_eq!(
        json["PriceTick"]["daily_candle"]["trade_stats"]["turnover_cents"],
        "9007200000000000"
    );
}

#[test]
fn fastest_compaction_keeps_six_second_auction_slots_and_completion() {
    let auction_tick = |seq, tick| Event::AuctionTick {
        seq,
        tick,
        phase: engine::TradingPhase::CallAuction,
        code: engine::StockId(0),
        indicative_price: Some(Money::from_cents(100)),
        matched_volume: seq,
        imbalance: 0,
    };
    let completed = Event::AuctionCompleted {
        opening_book: None,
        seq: 4,
        tick: 900,
        phase: engine::TradingPhase::CallAuction,
        code: engine::StockId(0),
        clearing_price: Some(Money::from_cents(100)),
        matched_volume: 3,
    };
    let compacted = compact_fastest_events(
        vec![
            auction_tick(1, 1),
            auction_tick(2, 6),
            auction_tick(3, 7),
            completed,
        ],
        15_300,
        900,
    );
    assert_eq!(compacted.len(), 3);
    assert!(matches!(compacted[0], Event::AuctionTick { seq: 2, .. }));
    assert!(matches!(compacted[1], Event::AuctionTick { seq: 3, .. }));
    assert!(matches!(
        compacted[2],
        Event::AuctionCompleted { seq: 4, .. }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn complete_and_advance_civil_day_handles_open_midday_running_ready_and_stale_generation() {
    use engine::session::protocol::{EngineUpdate, PausePreferences, ReplayGuard};

    let sink = crate::MemoryEventSink::new();
    let (event_tx, mut event_rx) = libos::native_async::mpsc::unbounded_channel();
    sink.listen(crate::ENGINE_EVENT_NAME, move |payload| {
        let _ = event_tx.send(payload);
    });

    let manager = SessionManager::default();
    let mut setup = diagnostic_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
    setup.ticks_per_day = 20;
    let session_id = manager.new_session(setup, 11, sink.clone()).await.unwrap();
    let handles = manager.lookup(&session_id).await.unwrap();

    // 过期世代被 1290 拒绝，且不推进状态。
    let stale = handles.complete_and_advance_civil_day(0).await.unwrap_err();
    assert!(
        matches!(stale, super::SendCommandError::Rejected(ref message) if message.contains("1290")),
        "过期世代必须返回 1290 拒绝，实际：{stale:?}"
    );
    assert_eq!(handles.runtime_snapshot().await.unwrap().tick, 0);

    // 场景 1：09:15（tick 0，暂停态）直接一键完结当日并进入下一自然日。
    let update_day1 = handles.complete_and_advance_civil_day(1).await.unwrap();
    assert!(update_day1.validate().is_ok());
    assert_eq!(update_day1.tick, 20);
    assert_eq!(update_day1.civil_date, "2030-01-03");
    assert_eq!(handles.runtime_snapshot().await.unwrap().day, 1);
    let status_day1 = handles.pacing_status().await.unwrap();
    assert!(!status_day1.running);
    assert!(!status_day1.speed_metrics.running);

    // 校验观察流严格按序收到当日 TickBatch(1..=20) 与 CivilUpdate。
    let mut guard = ReplayGuard::new(0, 0);
    let mut saw_ticks = Vec::new();
    let mut saw_civil = false;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !saw_civil {
            let raw = event_rx.recv().await.expect("观察流不应关闭");
            let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
            let lease: u64 = value["observer_lease"].as_str().unwrap().parse().unwrap();
            let ordinal: u64 = value["publication_ordinal"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            handles
                .acknowledge_observer(1, lease, ordinal)
                .await
                .unwrap();
            let update: EngineUpdate = serde_json::from_value(value["update"].clone()).unwrap();
            guard.ingest(&update).unwrap();
            match update {
                EngineUpdate::TickBatch(batch) => {
                    saw_ticks.extend(batch.frames.iter().map(|f| f.tick));
                }
                EngineUpdate::CivilUpdate(civil) => {
                    assert_eq!(civil.civil_date, "2030-01-03");
                    saw_civil = true;
                }
            }
        }
    })
    .await
    .expect("未在超时内收到日界前的完整 TickBatch 与 CivilUpdate");
    assert_eq!(saw_ticks, (1..=20).collect::<Vec<_>>());

    // 场景 2：运行态（running == true）下调用一键切日，原子暂停并推进到下一自然日。
    handles
        .set_pause_preferences(PausePreferences {
            pause_after_close: false,
            pause_before_open: false,
        })
        .await
        .unwrap();
    handles.set_speed(1.0).await.unwrap();
    handles.set_running(true).await.unwrap();
    assert!(handles.pacing_status().await.unwrap().running);

    let update_day2 = handles.complete_and_advance_civil_day(1).await.unwrap();
    assert!(update_day2.validate().is_ok());
    assert_eq!(update_day2.tick, 40);
    assert_eq!(update_day2.civil_date, "2030-01-04");
    assert_eq!(handles.runtime_snapshot().await.unwrap().day, 2);
    let status_day2 = handles.pacing_status().await.unwrap();
    assert!(!status_day2.running);
    assert!(!status_day2.speed_metrics.running);

    // 场景 3：完结周五（2030-01-04 -> 2030-01-05 周六休市日）后，在非交易日（civil_day_ready == true）
    // 调用一键切日，不产生虚假交易 tick，直接推进自然日至周日并保持 ReplayGuard 严格连续。
    let update_fri = handles.complete_and_advance_civil_day(1).await.unwrap();
    assert!(update_fri.validate().is_ok());
    assert_eq!(update_fri.tick, 60);
    assert_eq!(update_fri.civil_date, "2030-01-05");

    let update_sat = handles.complete_and_advance_civil_day(1).await.unwrap();
    assert!(update_sat.validate().is_ok());
    assert_eq!(update_sat.tick, 60);
    assert_eq!(update_sat.civil_date, "2030-01-06");
    assert_eq!(handles.runtime_snapshot().await.unwrap().day, 3);

    let mut saw_sunday_civil = false;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !saw_sunday_civil {
            let raw = event_rx.recv().await.expect("观察流不应关闭");
            let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
            let lease: u64 = value["observer_lease"].as_str().unwrap().parse().unwrap();
            let ordinal: u64 = value["publication_ordinal"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            handles
                .acknowledge_observer(1, lease, ordinal)
                .await
                .unwrap();
            let update: EngineUpdate = serde_json::from_value(value["update"].clone()).unwrap();
            guard.ingest(&update).unwrap();
            match update {
                EngineUpdate::TickBatch(batch) => {
                    saw_ticks.extend(batch.frames.iter().map(|f| f.tick));
                }
                EngineUpdate::CivilUpdate(civil) => {
                    if civil.civil_date == "2030-01-06" {
                        saw_sunday_civil = true;
                    }
                }
            }
        }
    })
    .await
    .expect("未在超时内收到完整的后续交易日与休市日更新流");
    assert_eq!(saw_ticks, (1..=60).collect::<Vec<_>>());

    manager
        .remove(&session_id)
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pacing_status_reflects_continuous_cross_day_run_and_auto_pause_after_close() {
    use engine::session::protocol::PausePreferences;

    let sink = crate::MemoryEventSink::new();
    let manager = SessionManager::default();
    let mut setup = diagnostic_setup();
    setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
    setup.ticks_per_day = 15;
    let session_id = manager.new_session(setup, 13, sink.clone()).await.unwrap();
    let handles = manager.lookup(&session_id).await.unwrap();

    let continuous = PausePreferences {
        pause_after_close: false,
        pause_before_open: false,
    };
    handles.set_pause_preferences(continuous).await.unwrap();
    handles.set_speed(f64::INFINITY).await.unwrap();
    handles.set_running(true).await.unwrap();

    // Fastest 自动跨日连跑至 day >= 2 时，权威节拍状态保持 running == true。
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if handles.runtime_snapshot().await.unwrap().day >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("Fastest 跨日连跑未推进到 day >= 2");

    let running_status = handles.pacing_status().await.unwrap();
    assert!(running_status.running);
    assert!(running_status.speed_metrics.running);
    assert_eq!(running_status.pause_preferences, continuous);

    // 切换为日终自动暂停后，引擎跑到下一个日界自动停机，pacing_status().running 变为 false。
    let pause_close = PausePreferences {
        pause_after_close: true,
        pause_before_open: false,
    };
    handles.set_pause_preferences(pause_close).await.unwrap();

    let paused_status = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let status = handles.pacing_status().await.unwrap();
            if !status.running {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("开启 pause_after_close 后未在日终自动暂停");

    assert!(!paused_status.running);
    assert!(!paused_status.speed_metrics.running);
    assert_eq!(paused_status.pause_preferences, pause_close);

    manager
        .remove(&session_id)
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
}
