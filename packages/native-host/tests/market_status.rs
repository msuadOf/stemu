//! 从原生客户端核对同一次读取中的时钟、节拍、ETF 和平准基金。
#![cfg(feature = "host-parity")]

use engine::session::{authority_contract::setup, protocol::PausePreferences};
use engine::{
    EtfConstituentWeight, EtfMarketConfig, Money, SecurityCategory, SessionSetup,
    StabilizationFundConfig, StabilizationPreset, StockCode, StockSpec,
};
use native_host::actor::{SendCommandError, SessionHandles, SessionManager};
use native_host::observer::{NativeEvent, NativeObserver};
use native_host::MarketStatus;
use std::sync::Arc;
use std::time::Duration;

fn with_etf() -> SessionSetup {
    let mut game = setup();
    game.npcs.retail_count = 6;
    game.stocks[0].total_shares = 10_000_000;
    game.stocks[0].float_shares = 5_000_000;
    let code = StockCode("510300".into());
    game.stocks.push(StockSpec {
        code: code.clone(),
        category: SecurityCategory::BroadMarketEtf,
        initial_price: Money::from_cents(400),
        ..game.stocks[0].clone()
    });
    game.etf_market = Some(EtfMarketConfig {
        etf_code: code.clone(),
        constituents: vec![EtfConstituentWeight {
            code: game.stocks[0].code.clone(),
            weight_bp: 10_000,
        }],
        hedging_enabled: true,
    });
    game.stabilization_fund = Some(StabilizationFundConfig::from_preset(
        code,
        StabilizationPreset::Standard,
        Money::from_cents(1_000_000_000),
        100_000,
    ));
    game
}

/// 暂停时两个旧接口应与新接口逐字段相等，读取不能修改市场状态。
async fn check(host: &SessionHandles, generation: u64) -> MarketStatus {
    let before = host.runtime_snapshot().await.unwrap();
    let status = host.market_status(generation).await.unwrap();
    assert_eq!(before, host.runtime_snapshot().await.unwrap());
    assert_eq!(
        status,
        MarketStatus {
            tick: before.tick,
            seq: before.seq,
            day: before.day,
            day_start_tick: before.day_timing.unwrap().day_start_tick,
            pacing: host.pacing_status().await.unwrap(),
            etf_market: before.etf_market,
            stabilization_fund: before.stabilization_fund,
        }
    );
    status
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn etf_and_clock_follow_the_same_step_and_civil_boundary() {
    let (mut observer, _) = NativeObserver::connect(&SessionManager::default(), with_etf(), 42)
        .await
        .unwrap();
    let host = Arc::clone(observer.handles());
    host.set_speed(2.0).await.unwrap();
    host.set_pause_preferences(PausePreferences {
        pause_after_close: true,
        pause_before_open: false,
    })
    .await
    .unwrap();
    let opening = check(&host, 1).await;
    assert_eq!(
        (opening.tick, opening.day, opening.day_start_tick),
        (0, 0, 0)
    );
    assert_eq!(opening.etf_market.unwrap().code.0, "510300");
    assert_eq!(opening.stabilization_fund.unwrap().shares, 100_000);
    assert!(observer.try_recv().unwrap().is_none());

    host.step_once(1).await.unwrap();
    let first = check(&host, 1).await;
    assert_eq!(first.tick, 1);
    let event = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(event) = observer.try_recv().unwrap() {
                return event;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let NativeEvent::Tick { batch, cursor } = event else {
        panic!("读取状态不能替换或确认行情事件")
    };
    assert_eq!(
        (batch.runtime.tick(), batch.runtime.seq()),
        (first.tick, first.seq)
    );
    observer.accept(cursor).unwrap();

    let civil = host.complete_and_advance_civil_day(1).await.unwrap();
    let next = check(&host, 1).await;
    assert_eq!((next.tick, next.seq), (civil.tick, civil.seq_to));
    assert_eq!((next.day, next.day_start_tick), (1, 4));
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabled_funds_stay_absent_and_restore_rejects_the_old_generation() {
    let (mut observer, _) = NativeObserver::connect(&SessionManager::default(), setup(), 42)
        .await
        .unwrap();
    let host = Arc::clone(observer.handles());
    let status = check(&host, 1).await;
    assert!(status.etf_market.is_none());
    assert!(status.stabilization_fund.is_none());

    host.complete_and_advance_civil_day(1).await.unwrap();
    let restored = host
        .restore(1, host.save(1, None).await.unwrap())
        .await
        .unwrap();
    observer.install_baseline(&restored).await.unwrap();
    assert!(matches!(
        host.market_status(1).await,
        Err(SendCommandError::Rejected(reason)) if reason == "STALE_SESSION_GENERATION"
    ));
    let current = check(&host, 2).await;
    assert_eq!(
        (current.tick, current.seq),
        (restored.snapshot.tick, restored.snapshot.seq)
    );
    host.shutdown().await.unwrap();
    assert!(matches!(
        host.market_status(2).await,
        Err(SendCommandError::ActorGone)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn running_etf_does_not_require_a_stabilization_fund() {
    let mut config = with_etf();
    config.stabilization_fund = None;
    let (observer, _) = NativeObserver::connect(&SessionManager::default(), config, 42)
        .await
        .unwrap();
    let host = observer.handles();
    host.set_running(true).await.unwrap();
    let active = host.market_status(1).await.unwrap();
    assert!(active.pacing.running && active.pacing.speed_metrics.running);
    assert!(active.etf_market.is_some());
    assert!(active.stabilization_fund.is_none());
    host.set_running(false).await.unwrap();
    assert!(!check(host, 1).await.pacing.running);
    host.shutdown().await.unwrap();
}
