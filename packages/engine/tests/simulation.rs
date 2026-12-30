//! 外部调用者只依赖引擎公开的受限本席查询、输入和调度。无需异步运行时。
#![cfg(feature = "verification-harness")]

use engine::session::{
    authority::{Authority, PacingStatus},
    protocol::PausePreferences,
    runner::{RequestedSpeed, BASE_TICK_MS},
};
use std::time::{Duration, Instant};

#[test]
fn public_pacing_uses_the_current_authority_sample_and_pause_preferences() {
    let now = Instant::now();
    let mut clock = Authority::new(BASE_TICK_MS, 12, now);
    let pause = PausePreferences {
        pause_after_close: true,
        pause_before_open: false,
    };
    clock.control_speed(2.0, 12, now, None).unwrap();
    clock.control_running(true, 12, now, None).unwrap();
    let status: PacingStatus = clock.pacing_status(14, pause, now + Duration::from_secs(1));
    assert!(status.running && status.speed_metrics.running);
    assert_eq!(status.pause_preferences, pause);
    assert_eq!(
        status.speed_metrics.requested,
        RequestedSpeed::Fixed { multiplier: 2.0 }
    );
    assert_eq!(status.speed_metrics.sample_ticks, 2);
    assert_eq!(status.speed_metrics.sample_duration_ms, 1000);
}

use engine::session::{authority_contract::setup, simulation::MarketStatus};
use engine::{
    AccountId, DayStatus, EtfConstituentWeight, EtfMarketConfig, Intent, LimitPrice, MarketCommit,
    Money, SecurityCategory, SessionSetup, Side, Simulation, StabilizationFundConfig,
    StabilizationPreset, StockCode, StockId, StockSpec,
};

fn buy() -> Intent {
    Intent::PlaceLimit {
        code: StockId(0),
        side: Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(1000)),
        qty: 100,
    }
}

#[test]
fn one_step_hands_the_matching_quote_and_account_to_the_player() {
    let mut market = Simulation::new(setup(), 7).unwrap();
    let order = market.input().submit(buy()).unwrap();
    let mut ticks = Vec::new();
    market.step(&mut |commit| ticks.push(commit)).unwrap();
    let [MarketCommit::Ticks(batch)] = ticks.as_slice() else {
        panic!("单步须且只须交出一拍")
    };
    let frame = &batch.frames[0];
    assert_eq!(batch.runtime.tick(), frame.tick);
    assert_eq!(batch.runtime.seq(), frame.seq_to);
    assert!(batch.runtime.processed_inputs().includes(&order));
    let baseline = market.baseline().unwrap();
    assert_eq!(baseline.snapshot.accounts.len(), 1);
    assert_eq!(
        &baseline.snapshot.accounts[&AccountId(0)],
        batch.runtime.account()
    );
    assert_eq!(
        &baseline.snapshot.markets,
        &frame.timeseries_payload.markets
    );
    assert_eq!(batch.runtime.working_orders().len(), 1);
    assert_eq!(baseline.working_orders[0].remaining_qty, 100);
    assert_eq!(market.status().tick, 1);
    market.shutdown().unwrap();
}

#[test]
fn a_failed_restore_keeps_the_session_and_a_successful_one_revokes_the_old_input() {
    let mut market = Simulation::new(setup(), 7).unwrap();
    let previous = market.input();
    let mut log = Vec::new();
    let day = market.advance_day(&mut |c| log.push(c)).unwrap();
    assert_eq!(day.next_status, DayStatus::Trading);
    let [MarketCommit::Ticks(batch), MarketCommit::Civil(civil)] = log.as_slice() else {
        panic!("先交出完整成交批次，再交出自然日界")
    };
    assert_eq!(batch.frames.len(), 4);
    assert_eq!(civil.tick, 4);
    assert_eq!(civil.refresh.snapshot.accounts.len(), 1);
    let key = market.baseline().unwrap().latest_checkpoint.unwrap();
    let save = market.save_candidate(&key).unwrap();
    let mut invalid = (*save).clone();
    invalid.snapshot.tick += 1;
    assert!(market.restore(invalid).is_err());
    assert_eq!(market.generation(), 1);
    let old = previous.submit(buy()).unwrap();
    market.set_speed(2.0).unwrap();
    market.set_running(true).unwrap();
    market.restore((*save).clone()).unwrap();
    assert_eq!(market.generation(), 2);
    assert!(!market.pacing().running);
    assert_eq!(
        market.pacing().speed_metrics.requested,
        RequestedSpeed::Fixed { multiplier: 2.0 }
    );
    assert!(previous.submit(buy()).is_err());
    assert!(market.recent_trades().is_empty());
    let current = market.input();
    let new = current.submit(buy()).unwrap();
    market.step(&mut |c| log.push(c)).unwrap();
    let Some(MarketCommit::Ticks(batch)) = log.last() else {
        panic!("恢复后须可继续")
    };
    assert!(!batch.runtime.processed_inputs().includes(&old));
    assert!(batch.runtime.processed_inputs().includes(&new));
    market.shutdown().unwrap();
    assert!(current.submit(buy()).is_err());
}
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

fn check_status(sim: &mut Simulation) -> MarketStatus {
    let before = sim.baseline().unwrap().snapshot;
    let status = sim.status();
    assert_eq!(before, sim.baseline().unwrap().snapshot);
    assert_eq!(
        status,
        MarketStatus {
            tick: before.tick,
            seq: before.seq,
            day: before.day,
            day_start_tick: before.day_timing.unwrap().day_start_tick,
            pacing: sim.pacing(),
            etf_market: before.etf_market,
            stabilization_fund: before.stabilization_fund,
        }
    );
    status
}

#[test]
fn etf_and_clock_follow_the_same_step_and_civil_boundary() {
    let mut market = Simulation::new(with_etf(), 42).unwrap();
    market.set_speed(2.0).unwrap();
    market
        .set_pause_preferences(PausePreferences {
            pause_after_close: true,
            pause_before_open: false,
        })
        .unwrap();
    let opening = check_status(&mut market);
    assert_eq!(
        (opening.tick, opening.day, opening.day_start_tick),
        (0, 0, 0)
    );
    assert_eq!(opening.etf_market.unwrap().code.0, "510300");
    assert_eq!(opening.stabilization_fund.unwrap().shares, 100_000);
    let mut commits = Vec::new();
    market.step(&mut |c| commits.push(c)).unwrap();
    let first = check_status(&mut market);
    assert_eq!(first.tick, 1);
    let MarketCommit::Ticks(batch) = &commits[0] else {
        panic!("缺少已提交的一拍")
    };
    assert_eq!(
        (batch.runtime.tick(), batch.runtime.seq()),
        (first.tick, first.seq)
    );
    market.advance_day(&mut |c| commits.push(c)).unwrap();
    let next = check_status(&mut market);
    let Some(MarketCommit::Civil(civil)) = commits.last() else {
        panic!("缺少日结")
    };
    assert_eq!((next.tick, next.seq), (civil.tick, civil.seq_to));
    assert_eq!((next.day, next.day_start_tick), (1, 4));
    market.shutdown().unwrap();
}

#[test]
fn running_etf_does_not_require_a_stabilization_fund() {
    for enabled in [false, true] {
        let mut config = if enabled { with_etf() } else { setup() };
        config.stabilization_fund = None;
        let mut market = Simulation::new(config, 42).unwrap();
        market.set_running(true).unwrap();
        let active = market.status();
        assert!(active.pacing.running && active.pacing.speed_metrics.running);
        assert_eq!(active.etf_market.is_some(), enabled);
        assert!(active.stabilization_fund.is_none());
        market.set_running(false).unwrap();
        assert!(!check_status(&mut market).pacing.running);
        market.shutdown().unwrap();
    }
}

#[test]
fn a_listing_keeps_the_settled_day_and_rotates_input_before_trading_resumes() {
    let mut config = setup();
    config.npcs.retail_count = 6;
    config.stocks[0].total_shares = 10_000_000;
    config.stocks[0].float_shares = 5_000_000;
    let spec = StockSpec {
        code: StockCode("605901".into()),
        initial_price: Money::from_cents(1500),
        total_shares: 100_000_000,
        float_shares: 30_000_000,
        ..config.stocks[0].clone()
    };
    let mut market = Simulation::new(config, 9).unwrap();
    let old = market.input();
    market.step(&mut |_| {}).unwrap();
    assert!(!market.at_open());
    market.advance_day(&mut |_| {}).unwrap();
    assert!(market.at_open());
    let id = market.list_stock(spec, 70_000_000).unwrap();
    assert!(old.submit(buy()).is_err());
    let listed = market.baseline().unwrap();
    assert!(listed
        .stock_catalog
        .iter()
        .any(|s| s.id == id && s.code == "605901"));
    assert!(listed
        .company_catalog
        .iter()
        .any(|c| c.listed_stock == Some(id)));
    assert!(listed.snapshot.daily_candles[&id].is_empty());
    assert!(listed.snapshot.markets.contains_key(&id));
    assert_eq!(
        listed.snapshot.accounts[&AccountId(0)].positions[&id].qty,
        70_000_000
    );
    for _ in 0..3 {
        market.step(&mut |_| {}).unwrap();
    }
    assert_eq!(market.status().tick, listed.snapshot.tick + 3);
    market.shutdown().unwrap();
}

#[test]
fn etf_status_uses_committed_prices_through_day_end() {
    let mut config = with_etf();
    config.stocks[0].code = StockCode("002156".into());
    config.stocks[0].exchange = engine::StockExchange::Shenzhen;
    config.etf_market.as_mut().unwrap().constituents[0].code = config.stocks[0].code.clone();
    config.npcs.retail_count = 64;
    config.ticks_per_day = 8;
    let stock = config.stock_catalog().unwrap().id("002156").unwrap();
    let mut market = Simulation::new(config, 42).unwrap();
    let opening = check_status(&mut market).etf_market.unwrap();
    market
        .input()
        .submit(Intent::PlaceLimit {
            code: stock,
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(1100)),
            qty: 1000,
        })
        .unwrap();
    let mut changed = false;
    let mut commits = Vec::new();
    for _ in 1..8 {
        market.step(&mut |c| commits.push(c)).unwrap();
        let Some(MarketCommit::Ticks(batch)) = commits.last() else {
            panic!("缺少连续竞价提交")
        };
        let quote = &batch.frames.last().unwrap().timeseries_payload.markets[&stock];
        let etf = check_status(&mut market).etf_market.unwrap();
        // 单成份股篮子每 500 份 ETF 对应 200 股，按本拍成交价四舍五入到分。
        let expected = (quote.last_price.cents() * 200 + 250) / 500;
        assert_eq!(etf.iopv.cents(), expected);
        changed |= etf.iopv != opening.iopv;
    }
    assert!(changed, "样本必须有成份股价格变动");
    market.advance_day(&mut |c| commits.push(c)).unwrap();
    let next = check_status(&mut market);
    let Some(MarketCommit::Civil(civil)) = commits.last() else {
        panic!("缺少自然日界")
    };
    assert_eq!(civil.refresh.snapshot.etf_market, next.etf_market);
    assert_eq!(
        civil.refresh.snapshot.stabilization_fund,
        next.stabilization_fund
    );
    market.shutdown().unwrap();
}

#[test]
fn a_manual_market_close_and_simulation_agree_on_the_next_days_first_tick() {
    let mut game = engine::GameSession::new(setup(), 7).unwrap();
    let mut driver = engine::runtime::drive::RuntimeDriver::from_session(&mut game).unwrap();
    for _ in 0..4 {
        driver.step_frame_equivalent(&mut game).unwrap();
        driver.install_market_views(&mut game).unwrap();
        driver.install_candles(&mut game).unwrap();
    }
    driver.day_end_with_runtime_market_day(&mut game).unwrap();

    let mut market = Simulation::new(setup(), 7).unwrap();
    market.advance_day(&mut |_| {}).unwrap();
    let next = market.status();
    assert_eq!((next.day, next.tick, next.day_start_tick), (1, 4, 4));
    assert_eq!(game.day_start_tick(), next.day_start_tick);
    assert_eq!(
        game.snapshot().day_timing.unwrap().day_start_tick,
        next.day_start_tick
    );

    driver.step_frame_equivalent(&mut game).unwrap();
    market.step(&mut |_| {}).unwrap();
    assert_eq!((game.day(), game.tick()), (1, 5));
    assert_eq!(game.tick(), market.status().tick);
    market.shutdown().unwrap();
}
