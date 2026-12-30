//! M0 观察借用与 Start 捕获生命周期回归。
use super::*;

type Observations = Vec<(
    crate::observation::PricePathObservation,
    crate::observation::TechnicalObservation,
)>;

fn source() -> Arc<crate::session::market_calendar_context::MarketCalendarSource> {
    static SOURCE: std::sync::OnceLock<
        Arc<crate::session::market_calendar_context::MarketCalendarSource>,
    > = std::sync::OnceLock::new();
    Arc::clone(SOURCE.get_or_init(|| {
        crate::session::market_calendar_context::MarketCalendarSource::new(
            crate::TradingCalendar::current_default_calendar().unwrap(),
            crate::CivilDate::from_iso("2026-01-05").unwrap(),
            (0..2)
                .map(|stock| {
                    (
                        crate::StockId(stock),
                        crate::calendar::CalendarExchange::Szse,
                    )
                })
                .collect(),
        )
        .unwrap()
    }))
}

fn stock(minutes: Vec<(u64, i64)>) -> super::super::protocol::StockPublic {
    super::super::protocol::StockPublic {
        opening_indicative: None,
        daily_active_turnover_cents: 0,
        daily_active_trade_count: 0,
        last_price: 100,
        last_close: 100,
        best_bid: None,
        best_ask: None,
        max_buy_price: 110,
        daily_upper_limit: 110,
        daily_lower_limit: 90,
        min_sell_price: 90,
        recent_prices: Vec::new(),
        minute_closes: minutes,
        minute_bars: Arc::new(Vec::new()),
        daily_bars: vec![(0, 110, 90, 100, 1)],
        daily_active: None,
        daily_total_completed: 1,
        daily_total_traded: 1,
        volume_today: 0,
        order_book_imbalance: 0.0,
        public_cutoff_serial: 0,
        depth_bids: Vec::new(),
        depth_asks: Vec::new(),
    }
}

fn snapshot(tick: u64, empty_stocks: bool) -> Arc<TickSnapshot> {
    let stocks = if empty_stocks {
        Vec::new()
    } else {
        vec![
            stock(vec![(240, 100), (241, 100), (242, 110)]),
            stock(vec![(240, 200), (241, 200), (242, 220)]),
        ]
    };
    Arc::new(TickSnapshot {
        repurchase_eligibility: Default::default(),
        calendar: source()
            .day(crate::CivilDate::from_iso("2026-01-05").unwrap())
            .unwrap()
            .tick(
                crate::session::exchange_calendar_model::SessionTickLayout {
                    ticks_per_day: 240,
                    auction_ticks: 2,
                    closing_auction_ticks: 2,
                },
                crate::session::exchange_calendar_model::SharedClockInput {
                    tick: tick.saturating_sub(1),
                    completed_shared_sessions: 0,
                    progress: crate::session::exchange_calendar_model::SharedDayProgress::Trading {
                        completed_ticks: tick.saturating_sub(1),
                    },
                },
            )
            .unwrap(),
        tick,
        market_minute: tick as u32,
        civil_date: crate::CivilDate::from_iso("2026-01-05").unwrap(),
        stocks: Arc::new(stocks),
    })
}

struct Harness {
    tx: Sender<GroupIn>,
    up: libos::wait::coordinator::CoordinatorReceiver<UpMsg>,
    handle: std::thread::JoinHandle<Result<(), RuntimeError>>,
    _desk: Receiver<super::super::protocol::DeskMsg>,
}

fn spawn(snapshot: Option<Arc<TickSnapshot>>) -> Harness {
    let mut state = GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![GroupAccount::new(1_000_000, 2)],
        chunk: 8,
        lot: 100,
        config: Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_, _| TickPlan::default()),
    });
    state.auction_ticks = 2;
    state.closing_auction_ticks = 2;
    state.bind_calendar(
        source(),
        (0..2)
            .map(|stock| {
                (
                    crate::StockId(stock),
                    crate::calendar::CalendarExchange::Szse,
                )
            })
            .collect(),
    );
    state.snapshot = snapshot;
    let (tx, rx) = std::sync::mpsc::channel();
    let (up_tx, up) = libos::wait::coordinator::coordinator_channel();
    let (desk_tx, _desk) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        group_main(
            state,
            vec![desk_tx.clone(), desk_tx],
            rx,
            super::super::worker_context::WorkerContext {
                up_tx,
                abort: Arc::new(AtomicBool::new(false)),
                shutdown: Arc::new(AtomicBool::new(false)),
                watchdog: super::super::watchdog::WatchdogConfig {
                    normal: Duration::from_secs(2),
                    long: Duration::from_secs(2),
                },
                capture: Arc::new(std::sync::Mutex::new(
                    crate::verification_evidence::current_phase_timing_binding(),
                )),
            },
        )
    });
    Harness {
        tx,
        up,
        handle,
        _desk,
    }
}

impl Harness {
    fn echo(&self) -> Observations {
        self.tx.send(GroupIn::EchoObservations).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match self.up.recv_deadline(remaining, false) {
                Ok(UpMsg::GroupObservations {
                    group: 0,
                    observations,
                }) => return observations,
                Ok(UpMsg::Failed { error, .. }) => panic!("组线程失败：{error:?}"),
                Ok(_) => continue,
                Err(error) => panic!("一秒内未收到观察：{error:?}"),
            }
        }
    }

    fn start(&self, tick: u64, empty_stocks: bool) {
        self.tx
            .send(GroupIn::Start {
                tick,
                snapshot: snapshot(tick, empty_stocks),
            })
            .unwrap();
    }

    fn inject(&self, stock: u16, minutes: Vec<(u64, i64)>) {
        self.tx
            .send(GroupIn::InjectObservationMinutes { stock, minutes })
            .unwrap();
    }

    fn shutdown(self) {
        self.tx.send(GroupIn::Shutdown).unwrap();
        self.handle.join().unwrap().unwrap();
    }
}

fn ratio(observations: &Observations, stock: usize) -> f64 {
    observations[stock]
        .0
        .one_minute
        .return_ratio
        .unwrap_or_else(|| panic!("股 {stock} 一分钟收益缺失：{:?}", observations[stock].0))
}

#[test]
fn overrides_capture_at_start_and_continue_keeps_current_tick() {
    let h = spawn(None);
    h.inject(0, vec![(240, 50), (241, 50), (242, 100)]);
    h.start(1, false);
    let first = h.echo();
    assert_eq!(first.len(), 2);
    assert!((ratio(&first, 0) - 1.0).abs() < 1e-12);
    assert!(
        (ratio(&first, 1) - 0.1).abs() < 1e-12,
        "未 override 股读 snapshot"
    );
    h.inject(0, Vec::new());
    assert_eq!(h.echo(), first, "mid-tick 替换不得改变当前 Echo");
    h.tx.send(GroupIn::Continue { tick: 1, round: 1 }).unwrap();
    assert_eq!(h.echo(), first, "Continue 保持 Start 捕获值");
    h.start(2, false);
    let empty = h.echo();
    assert_eq!(empty.len(), 2);
    assert_eq!(
        empty[0].0.one_minute.return_ratio, None,
        "空 Vec override 生效"
    );
    assert!((ratio(&empty, 1) - 0.1).abs() < 1e-12);
    h.shutdown();
}

#[test]
fn echo_matches_chain_observation_before_and_after_continue() {
    let h = spawn(None);
    h.start(1, false);
    let first = h.echo();
    let snap = snapshot(1, false);
    let inputs = vec![ObservationInputs::default(); 2];
    let facts = crate::company::CompanyReadFacts::new(
        [
            (crate::StockId(0), crate::company::CompanyId(0)),
            (crate::StockId(1), crate::company::CompanyId(1)),
        ]
        .into(),
        [
            (
                crate::company::CompanyId(0),
                (crate::company::CompanyKind::Industrial, 1),
            ),
            (
                crate::company::CompanyId(1),
                (crate::company::CompanyKind::Industrial, 1),
            ),
        ]
        .into(),
    )
    .unwrap();
    let chain = build_chain_observation(
        &inputs,
        &snap,
        240,
        2,
        2,
        &Arc::new(crate::information::PublicLibrary::default()),
        &facts,
    );
    for (stock, observation) in first.iter().enumerate() {
        assert_eq!(observation.0, chain.paths[&crate::StockId(stock as u32)]);
        assert_eq!(
            observation.1,
            chain.technical[&crate::StockId(stock as u32)]
        );
    }
    h.tx.send(GroupIn::Continue { tick: 1, round: 1 }).unwrap();
    assert_eq!(h.echo(), first);
    h.shutdown();
}

#[test]
fn echo_without_snapshot_and_with_empty_snapshot_stocks_keeps_defaults() {
    let h = spawn(None);
    let defaults = h.echo();
    assert_eq!(defaults.len(), 2);
    assert_eq!(defaults[0].0.one_minute.return_ratio, None);
    assert_eq!(defaults[0].1.valid_sample_count, 0);
    h.start(1, true);
    assert_eq!(
        h.echo(),
        defaults,
        "空 snapshot.stocks 仍输出 n_stocks 默认观察"
    );
    h.shutdown();
}

#[test]
fn rejected_start_does_not_capture_observation_override() {
    let mut state = GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![GroupAccount::new(1_000_000, 2)],
        chunk: 8,
        lot: 100,
        config: Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_, _| TickPlan::default()),
    });
    let override_minutes = Arc::new(vec![(240, 50), (241, 50), (242, 100)]);
    state
        .observation_overrides
        .insert(0, Arc::clone(&override_minutes));
    state.snapshot = Some(snapshot(1, false));
    state.staging_deferred.push(DeferredBatch {
        stock: 0,
        fills: Vec::new(),
        actions: Vec::new(),
        touched: Vec::new(),
    });
    let (up_tx, _up) = libos::wait::coordinator::coordinator_channel();
    let error = state
        .handle_start(1, &[], &up_tx)
        .expect_err("Start 防御检查必须失败");
    assert!(matches!(error, RuntimeError::ProtocolInvariant { .. }));
    assert_eq!(
        state.observation_inputs[0].minute_override, None,
        "失败 Start 不得提前修改捕获槽"
    );
}

fn observation_stock(minutes: Vec<(u64, i64)>) -> super::super::protocol::StockPublic {
    let mut stock = stock(minutes);
    stock.daily_bars = Vec::new();
    stock.daily_active = None;
    stock.daily_total_completed = 0;
    stock.daily_total_traded = 0;
    stock
}

#[test]
fn observation_minutes_borrow_snapshot_override_and_empty_override() {
    let stock = observation_stock(vec![(1, 100), (2, 110)]);
    let inputs = ObservationInputs::default();
    assert_eq!(inputs.minutes(None), &[]);
    assert_eq!(inputs.minutes(Some(&stock)), stock.minute_closes.as_slice());
    assert!(std::ptr::eq(
        inputs.minutes(Some(&stock)),
        stock.minute_closes.as_slice()
    ));
    let empty = Arc::new(Vec::new());
    let overridden = ObservationInputs {
        minute_override: Some(Arc::clone(&empty)),
    };
    assert!(overridden.minutes(Some(&stock)).is_empty());
    assert!(Arc::ptr_eq(
        overridden.minute_override.as_ref().unwrap(),
        &empty
    ));
}

#[test]
fn observation_golden_minute_returns_cross_day_and_nonpositive_closes() {
    let stock = observation_stock(vec![(238, 100), (239, 0), (240, 110), (241, 220)]);
    let (path, _) = ObservationInputs::default().build_observations(Some(&stock));
    assert_eq!(path.one_minute.requested_span, 1);
    assert_eq!(path.one_minute.available_span, 1);
    assert!((path.one_minute.return_ratio.unwrap() - 1.0).abs() < 1e-12);
    assert_eq!(path.intraday.requested_span, 2);
    assert_eq!(path.intraday.return_ratio, None);
    let mut with_open = stock.clone();
    with_open.daily_active = Some((0, 0, 0, 0, 1));
    let (path, _) = ObservationInputs::default().build_observations(Some(&with_open));
    assert!((path.intraday.return_ratio.unwrap() - 219.0).abs() < 1e-12);
}

#[test]
fn observation_golden_daily_indices_zero_volume_and_active_open() {
    let mut stock = observation_stock(vec![(240, 150)]);
    stock.daily_bars = vec![
        (90, 110, 90, 100, 1),
        (0, 0, 0, 0, 0),
        (110, 130, 110, 120, 1),
        (130, 150, 130, 140, 1),
    ];
    stock.daily_bars.push((140, 160, 140, 150, 1));
    stock.daily_total_completed = 5;
    stock.daily_total_traded = 4;
    let inputs = ObservationInputs::default();
    let (path, technical) = inputs.build_observations(Some(&stock));
    assert_eq!(path.five_day.available_span, 5);
    assert!((path.five_day.return_ratio.unwrap() - 0.5).abs() < 1e-12);
    assert_eq!(path.intraday.return_ratio, None);
    assert_eq!(technical.valid_sample_count, 4);
    assert!(matches!(
        technical.sma60,
        Err(crate::strategy::TechnicalError::InsufficientHistory {
            available: 4,
            required: 60
        })
    ));
    stock.daily_active = Some((0, 0, 0, 0, 0));
    let (path, technical) = inputs.build_observations(Some(&stock));
    assert_eq!(path.intraday.return_ratio, None);
    assert_eq!(technical.valid_sample_count, 4);
    stock.daily_active = Some((100, 110, 90, 105, 1));
    stock.daily_total_traded = 5;
    let (path, technical) = inputs.build_observations(Some(&stock));
    assert!((path.intraday.return_ratio.unwrap() - 0.5).abs() < 1e-12);
    assert_eq!(technical.valid_sample_count, 5);
}

#[test]
fn observation_golden_technical_window_keeps_sixty_traded_days() {
    let mut stock = observation_stock(vec![(240, 6_300)]);
    stock.daily_bars = (0..61)
        .map(|day| {
            (
                0,
                (day + 1) * 100 + 10,
                (day + 1) * 100 - 10,
                (day + 1) * 100,
                1,
            )
        })
        .collect();
    stock.daily_bars.insert(10, (0, 0, 0, 0, 0));
    stock.daily_total_completed = 62;
    stock.daily_total_traded = 61;
    let (_, technical) = ObservationInputs::default().build_observations(Some(&stock));
    assert_eq!(technical.valid_sample_count, 61);
    assert_eq!(
        technical.sma60.as_ref().unwrap().average,
        Money::from_cents(3_150)
    );
    assert_eq!(
        technical.sma20.as_ref().unwrap().average,
        Money::from_cents(5_150)
    );
}
