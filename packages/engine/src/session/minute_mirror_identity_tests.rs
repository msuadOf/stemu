use super::*;

const MINUTE_FIXTURE_TICKS_PER_DAY: u64 = 6;
const MINUTE_FIXTURE_RESERVE: usize = 256;
const TEST_STOCK: StockId = StockId(0);
const SELLER: AccountId = AccountId(1);
const BUYER: AccountId = AccountId(0);

#[derive(Clone, Debug, PartialEq, Eq)]
struct VecIdentity<T> {
    ptr: usize,
    capacity: usize,
    len: usize,
    content: Vec<T>,
}

fn record_vec_identity<T: Clone>(values: &Vec<T>) -> VecIdentity<T> {
    VecIdentity {
        ptr: values.as_ptr() as usize,
        capacity: values.capacity(),
        len: values.len(),
        content: values.to_vec(),
    }
}

fn record_minute_identities(
    values: &BTreeMap<StockId, Vec<MarketMinuteClose>>,
) -> BTreeMap<StockId, VecIdentity<MarketMinuteClose>> {
    values
        .iter()
        .map(|(&code, values)| (code, record_vec_identity(values)))
        .collect()
}

fn record_bar_identities(
    values: &BTreeMap<StockId, Vec<crate::runtime::MinuteBarFact>>,
) -> BTreeMap<StockId, VecIdentity<crate::runtime::MinuteBarFact>> {
    values
        .iter()
        .map(|(&code, values)| (code, record_vec_identity(values)))
        .collect()
}

fn reserve_minute_storage(game: &mut GameSession) {
    for values in game.state.market_minute_closes.values_mut() {
        values.reserve(MINUTE_FIXTURE_RESERVE);
    }
    for values in game.state.market_minute_bars.values_mut() {
        values.reserve(MINUTE_FIXTURE_RESERVE);
    }
}

/// 复用 retained_history 的真实买卖夹具，但延长交易日，避免第二拍立即日结清空分钟数据。
fn first_continuous_trade(ticks_per_day: u64) -> GameSession {
    let mut setup = super::npc_working_quote_tests::quote_setup(1);
    setup.start_date = crate::calendar::CivilDate::from_ymd(2026, 1, 5).unwrap();
    setup.ticks_per_day = ticks_per_day;
    setup.closing_auction_ticks = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 0;
    setup.npcs.hot_count = 0;
    let mut game = GameSession::new(setup, 7).unwrap();
    let member = game
        .join_market(
            crate::session::OpaqueSubjectId::new("minute-mirror-seller".to_owned()).unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(member.account_id, SELLER);
    game.state
        .accounts
        .get_mut(&SELLER)
        .unwrap()
        .fixture_set_positions(BTreeMap::from([(
            TEST_STOCK,
            crate::account::Position::from_restored_parts(200, 0, 199_000, 0),
        )]));
    game.enqueue_player_intent(
        SELLER,
        Intent::PlaceLimit {
            code: TEST_STOCK,
            side: crate::Side::Sell,
            price: crate::LimitPrice::Fixed(Money::from_cents(995)),
            qty: 100,
        },
    )
    .unwrap();
    let opening = game.step_via_runtime().unwrap();
    assert!(opening
        .iter()
        .any(|event| matches!(event, Event::OrderAccepted { .. })));
    game.enqueue_player_intent(
        BUYER,
        Intent::PlaceLimit {
            code: TEST_STOCK,
            side: crate::Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(995)),
            qty: 100,
        },
    )
    .unwrap();
    let continuous = game.step_via_runtime().unwrap();
    assert!(continuous
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));
    game
}

fn minute_mirror_fixture_with_ticks(ticks_per_day: u64) -> GameSession {
    let game = first_continuous_trade(ticks_per_day);
    assert!(!game.state.market_minute_closes[&TEST_STOCK].is_empty());
    assert!(!game.state.market_minute_bars[&TEST_STOCK].is_empty());
    game
}

fn minute_mirror_fixture() -> GameSession {
    minute_mirror_fixture_with_ticks(MINUTE_FIXTURE_TICKS_PER_DAY)
}

fn minute_mirror_fixture_with_suffix() -> GameSession {
    let mut game = minute_mirror_fixture_with_ticks(240);
    let old_closes = game.state.market_minute_closes[&TEST_STOCK].clone();
    let old_bars = game.state.market_minute_bars[&TEST_STOCK].clone();
    for (account, side) in [(SELLER, crate::Side::Sell), (BUYER, crate::Side::Buy)] {
        game.enqueue_player_intent(
            account,
            Intent::PlaceLimit {
                code: TEST_STOCK,
                side,
                price: crate::LimitPrice::Fixed(Money::from_cents(995)),
                qty: 100,
            },
        )
        .unwrap();
    }
    assert!(game
        .step_via_runtime()
        .unwrap()
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));
    let driver = game.runtime_driver.as_ref().unwrap();
    let driver = driver.lock().unwrap();
    let view = &driver.world_public_views()[0];
    assert!(view.minute_closes.len() > old_closes.len());
    assert!(view.minute_bars.len() > old_bars.len());
    drop(driver);
    let closes = game
        .state
        .market_minute_closes
        .get_mut(&TEST_STOCK)
        .unwrap();
    closes.clear();
    closes.extend(old_closes);
    let bars = game.state.market_minute_bars.get_mut(&TEST_STOCK).unwrap();
    bars.clear();
    bars.extend(old_bars);
    game
}

fn minute_mirror_static_fixture() -> GameSession {
    let mut setup = super::npc_working_quote_tests::quote_setup(1);
    setup.start_date = crate::calendar::CivilDate::from_ymd(2026, 1, 5).unwrap();
    setup.ticks_per_day = MINUTE_FIXTURE_TICKS_PER_DAY;
    setup.npcs.inst_count = 0;
    let mut game = GameSession::new(setup, 7).unwrap();
    let price = Money::from_cents(995);
    game.state.market_minute_closes.insert(
        TEST_STOCK,
        vec![MarketMinuteClose {
            absolute_trading_minute: 0,
            close: price,
        }],
    );
    game.state.market_minute_bars.insert(
        TEST_STOCK,
        vec![crate::runtime::MinuteBarFact {
            minute_of_day: 570,
            phase: crate::runtime::MinuteBarPhase::Continuous,
            open: price,
            high: price,
            low: price,
            close: price,
            volume_shares: 100,
            turnover_cents: 99_500,
            trade_count: 1,
        }],
    );
    game
}

fn extract_function_body<'a>(source: &'a str, function_name: &str) -> &'a str {
    let function = source
        .find(&format!("fn {function_name}"))
        .unwrap_or_else(|| panic!("源码缺少函数 {function_name}"));
    let open = source[function..]
        .find('{')
        .unwrap_or_else(|| panic!("函数 {function_name} 缺少函数体"));
    let open = function + open;
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    for (offset, byte) in bytes.iter().enumerate().skip(open) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[open + 1..offset];
                }
            }
            _ => {}
        }
    }
    panic!("函数 {function_name} 的函数体未闭合");
}

fn forbidden_minute_table_clones(body: &str) -> Vec<&'static str> {
    [
        "self.state.market_minute_closes.clone()",
        "self.state.market_minute_bars.clone()",
    ]
    .into_iter()
    .filter(|needle| body.contains(needle))
    .collect()
}

#[test]
fn minute_mirror_source_guard_rejects_whole_table_clones() {
    let source = include_str!("runtime_mirror.rs");
    let body = extract_function_body(source, "prepare_runtime_mirror_with_epoch");
    assert_eq!(
        forbidden_minute_table_clones(body),
        Vec::<&str>::new(),
        "普通镜像准备不得整表克隆分钟 closes/bars"
    );
}

#[test]
fn minute_mirror_source_guard_legacy_negative_control_detects_both_clones() {
    let legacy = r#"
fn legacy_prepare() {
    let minutes = self.state.market_minute_closes.clone();
    let bars = self.state.market_minute_bars.clone();
}
"#;
    let body = extract_function_body(legacy, "legacy_prepare");
    assert_eq!(
        forbidden_minute_table_clones(body),
        vec![
            "self.state.market_minute_closes.clone()",
            "self.state.market_minute_bars.clone()",
        ]
    );
}

#[test]
fn minute_mirror_ordinary_tick_keeps_vec_identity_and_appends_once() {
    let mut game = minute_mirror_fixture_with_ticks(240);
    reserve_minute_storage(&mut game);
    let before_minutes = record_minute_identities(&game.state.market_minute_closes);
    let before_bars = record_bar_identities(&game.state.market_minute_bars);
    game.enqueue_player_intent(
        SELLER,
        Intent::PlaceLimit {
            code: TEST_STOCK,
            side: crate::Side::Sell,
            price: crate::LimitPrice::Fixed(Money::from_cents(995)),
            qty: 100,
        },
    )
    .unwrap();
    game.enqueue_player_intent(
        BUYER,
        Intent::PlaceLimit {
            code: TEST_STOCK,
            side: crate::Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(995)),
            qty: 100,
        },
    )
    .unwrap();

    game.step_via_runtime().unwrap();

    let after_minutes = record_minute_identities(&game.state.market_minute_closes);
    let after_bars = record_bar_identities(&game.state.market_minute_bars);
    assert_eq!(before_minutes.len(), after_minutes.len());
    assert_eq!(before_bars.len(), after_bars.len());
    for (&code, before) in &before_minutes {
        let after = &after_minutes[&code];
        assert_eq!(after.ptr, before.ptr, "minutes Vec 不得整表替换：{code:?}");
        assert_eq!(
            after.capacity, before.capacity,
            "minutes 容量不得变化：{code:?}"
        );
        assert_eq!(after.len, before.len + 1);
        assert_eq!(
            &after.content[..before.content.len()],
            before.content,
            "minutes 旧前缀必须保留：{code:?}"
        );
    }
    for (&code, before) in &before_bars {
        let after = &after_bars[&code];
        assert_eq!(after.ptr, before.ptr, "bars Vec 不得整表替换：{code:?}");
        assert_eq!(
            after.capacity, before.capacity,
            "bars 容量不得变化：{code:?}"
        );
        assert_eq!(after.len, before.len + 1);
        assert_eq!(
            &after.content[..before.content.len()],
            before.content,
            "bars 旧前缀必须保留：{code:?}"
        );
    }
}

#[test]
fn minute_mirror_no_refresh_static_full_keeps_vec_storage_unchanged() {
    let mut game = minute_mirror_static_fixture();
    reserve_minute_storage(&mut game);
    let before_minutes = record_minute_identities(&game.state.market_minute_closes);
    let before_bars = record_bar_identities(&game.state.market_minute_bars);
    let mut driver = crate::runtime::drive::RuntimeDriver::from_session(&mut game).unwrap();
    let input = driver.prepare_static_driver_projection(&game).unwrap();
    let read = input.static_read.as_ref().unwrap();
    assert!(!read.refresh_market, "夹具必须构造真实 no-refresh 静点");
    let prepared = game
        .prepare_runtime_mirror(&mut driver, input, game.tick())
        .unwrap();
    let ack = game
        .validate_runtime_mirror_source(&driver, &prepared)
        .unwrap();
    game.install_runtime_mirror(&mut driver, prepared);
    driver.ack_prepared_mirror(ack);
    game.runtime_driver = Some(std::sync::Mutex::new(driver));

    assert_eq!(
        record_minute_identities(&game.state.market_minute_closes),
        before_minutes,
        "no-refresh Full 不得克隆并替换 minutes"
    );
    assert_eq!(
        record_bar_identities(&game.state.market_minute_bars),
        before_bars,
        "no-refresh Full 不得克隆并替换 bars"
    );
}

#[test]
fn minute_mirror_day_end_clear_keeps_vec_storage_and_keys() {
    let mut game = minute_mirror_fixture();
    reserve_minute_storage(&mut game);
    let before_minutes = record_minute_identities(&game.state.market_minute_closes);
    let before_bars = record_bar_identities(&game.state.market_minute_bars);
    let day = game.day();

    for _ in game.tick()..MINUTE_FIXTURE_TICKS_PER_DAY {
        game.step_via_runtime().unwrap();
    }

    assert_eq!(game.day(), day + 1, "必须经过真实自动日结");
    let after_minutes = record_minute_identities(&game.state.market_minute_closes);
    let after_bars = record_bar_identities(&game.state.market_minute_bars);
    assert_eq!(
        before_minutes.keys().collect::<Vec<_>>(),
        after_minutes.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        before_bars.keys().collect::<Vec<_>>(),
        after_bars.keys().collect::<Vec<_>>()
    );
    for (&code, before) in &before_minutes {
        let after = &after_minutes[&code];
        assert_eq!(after.len, 0, "日结必须清空 minutes：{code:?}");
        assert!(after.content.is_empty());
        assert_eq!(
            after.ptr, before.ptr,
            "日结 clear 必须保留 minutes ptr：{code:?}"
        );
        assert_eq!(
            after.capacity, before.capacity,
            "日结 clear 必须保留 minutes 容量：{code:?}"
        );
    }
    for (&code, before) in &before_bars {
        let after = &after_bars[&code];
        assert_eq!(after.len, 0, "日结必须清空 bars：{code:?}");
        assert!(after.content.is_empty());
        assert_eq!(
            after.ptr, before.ptr,
            "日结 clear 必须保留 bars ptr：{code:?}"
        );
        assert_eq!(
            after.capacity, before.capacity,
            "日结 clear 必须保留 bars 容量：{code:?}"
        );
    }
}

fn minute_public_view() -> crate::runtime::StockPublic {
    let mut game = minute_mirror_static_fixture();
    let driver = crate::runtime::drive::RuntimeDriver::from_session(&mut game).unwrap();
    driver.world_public_views()[0].clone()
}

fn minute_bar(
    minute_of_day: u16,
    phase: crate::runtime::MinuteBarPhase,
    volume_shares: u64,
) -> crate::runtime::MinuteBarFact {
    let price = Money::from_cents(995);
    crate::runtime::MinuteBarFact {
        minute_of_day,
        phase,
        open: price,
        high: price,
        low: price,
        close: price,
        volume_shares,
        turnover_cents: 99_500,
        trade_count: 1,
    }
}

#[test]
fn minute_mirror_multi_stock_mixed_closed_only_appends_open_stock() {
    let mut setup = super::npc_working_quote_tests::quote_setup(0);
    setup.start_date = crate::calendar::CivilDate::from_iso("2030-01-02").unwrap();
    setup.ticks_per_day = 2;
    setup.auction_ticks = 0;
    setup.closing_auction_ticks = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 0;
    setup.npcs.hot_count = 0;
    setup.stocks[0].float_shares = 0;
    setup.stocks[0].exchange = crate::StockExchange::Shenzhen;
    setup.stocks[0].code = crate::StockCode("000001".into());
    setup.stocks.push(setup.stocks[0].clone());
    setup.stocks[1].code = crate::StockCode("600101".into());
    setup.stocks[1].exchange = crate::StockExchange::Shanghai;
    let initial = GameSession::new(setup, 73).unwrap();
    let mut save = initial.save().unwrap();
    save.civil_clock
        .policy
        .official_coverage
        .push(crate::calendar::OfficialCoverageEntry::new(
            crate::calendar::CalendarExchange::Sse,
            2030,
            vec![(
                crate::calendar::CivilDate::from_iso("2030-01-01").unwrap(),
                initial.civil_date(),
            )],
            "synthetic-minute-mirror-mixed-calendar".into(),
            "synthetic-minute-mirror-mixed-calendar-source".into(),
        ));
    save.civil_clock
        .policy
        .official_coverage
        .sort_by_key(|entry| (entry.exchange, entry.year));
    save.civil_clock.policy_digest = Some(
        crate::calendar::CalendarPolicy::from_parts(save.civil_clock.policy.clone())
            .unwrap()
            .content_digest()
            .to_string(),
    );
    let mut game = GameSession::restore(&save).unwrap();
    let open = StockId(0);
    let closed = StockId(1);
    let closed_close = MarketMinuteClose {
        absolute_trading_minute: 999,
        close: Money::from_cents(123),
    };
    let closed_bar = minute_bar(571, crate::runtime::MinuteBarPhase::Continuous, 7);
    game.state
        .market_minute_closes
        .insert(closed, vec![closed_close]);
    game.state
        .market_minute_bars
        .insert(closed, vec![closed_bar]);
    reserve_minute_storage(&mut game);
    let before_open = record_minute_identities(&game.state.market_minute_closes)[&open].clone();
    let before_closed_minutes =
        record_minute_identities(&game.state.market_minute_closes)[&closed].clone();
    let before_closed_bars = record_bar_identities(&game.state.market_minute_bars)[&closed].clone();
    let mut driver = crate::runtime::drive::RuntimeDriver::from_session(&mut game).unwrap();
    let calendar = game.prepare_market_calendar_tick().unwrap().1;
    let calendar = crate::runtime::drive::PreparedDriverCalendar::MarketTick(calendar);
    assert!(calendar.stock_is_open(open).unwrap());
    assert!(!calendar.stock_is_open(closed).unwrap());

    driver.step(&mut game).unwrap();

    let after_open = &record_minute_identities(&game.state.market_minute_closes)[&open];
    assert!(
        after_open.len > before_open.len,
        "开放股票必须追加本拍分钟收盘"
    );
    assert_eq!(after_open.ptr, before_open.ptr);
    assert_eq!(
        record_minute_identities(&game.state.market_minute_closes)[&closed],
        before_closed_minutes,
        "休市股票不得校验或替换旧 minutes"
    );
    assert_eq!(
        record_bar_identities(&game.state.market_minute_bars)[&closed],
        before_closed_bars,
        "休市股票不得校验或替换旧 bars"
    );
}

#[test]
fn minute_mirror_zero_suffix_does_not_prepare_tail() {
    let mut view = minute_public_view();
    view.minute_closes = vec![(0, 995), (1, 996)];
    view.minute_bars = std::sync::Arc::new(vec![minute_bar(
        570,
        crate::runtime::MinuteBarPhase::Continuous,
        100,
    )]);
    let closes = vec![
        MarketMinuteClose {
            absolute_trading_minute: 0,
            close: Money::from_cents(995),
        },
        MarketMinuteClose {
            absolute_trading_minute: 1,
            close: Money::from_cents(996),
        },
    ];
    let bars = view.minute_bars.as_ref().clone();
    assert_eq!(
        super::runtime_mirror::prepare_runtime_minute_tail_for_test(
            TEST_STOCK, &view, &closes, &bars
        )
        .unwrap(),
        None
    );
}

#[test]
fn minute_mirror_static_refresh_appends_view_suffix() {
    let mut game = minute_mirror_fixture_with_ticks(240);
    let mut driver = game.runtime_driver.take().unwrap().into_inner().unwrap();
    let expected: Vec<_> = driver.world_public_views()[0]
        .minute_closes
        .iter()
        .map(|(minute, close)| MarketMinuteClose {
            absolute_trading_minute: *minute,
            close: Money::from_cents((*close).max(1)),
        })
        .collect();
    assert!(!expected.is_empty(), "refresh 夹具必须已有分钟来源");
    game.state
        .market_minute_closes
        .get_mut(&TEST_STOCK)
        .unwrap()
        .clear();
    game.state
        .market_minute_bars
        .get_mut(&TEST_STOCK)
        .unwrap()
        .clear();
    let input = driver.prepare_flush_driver_projection(&game).unwrap();
    let prepared = game
        .prepare_runtime_mirror(&mut driver, input, game.tick())
        .unwrap();
    let ack = game
        .validate_runtime_mirror_source(&driver, &prepared)
        .unwrap();
    game.install_runtime_mirror(&mut driver, prepared);
    driver.ack_prepared_mirror(ack);
    assert_eq!(game.state.market_minute_closes[&TEST_STOCK], expected);
}

#[test]
fn minute_mirror_rejects_illegal_close_sources() {
    let cases = [
        (
            "长度回退",
            vec![(0, 995), (1, 996)],
            vec![(0, 995)],
            "长度回退",
        ),
        (
            "前缀漂移",
            vec![(0, 995), (1, 996)],
            vec![(0, 994), (1, 996)],
            "前缀漂移",
        ),
        ("乱序", vec![], vec![(1, 995), (1, 996)], "严格递增"),
    ];
    for (name, old, view, expected) in cases {
        let mut public = minute_public_view();
        public.minute_closes = view;
        let old: Vec<_> = old
            .into_iter()
            .map(|(minute, close)| MarketMinuteClose {
                absolute_trading_minute: minute,
                close: Money::from_cents(close),
            })
            .collect();
        let error = super::runtime_mirror::prepare_runtime_minute_tail_for_test(
            TEST_STOCK,
            &public,
            &old,
            &[],
        )
        .unwrap_err();
        assert!(
            error.contains(expected),
            "{name} 应报告 {expected}，实际：{error}"
        );
    }
}

#[test]
fn minute_mirror_rejects_illegal_bar_sources() {
    let first = minute_bar(570, crate::runtime::MinuteBarPhase::Continuous, 100);
    let second = minute_bar(571, crate::runtime::MinuteBarPhase::Continuous, 101);
    let cases = [
        ("长度回退", vec![first, second], vec![first], "长度回退"),
        (
            "前缀漂移",
            vec![first],
            vec![minute_bar(
                570,
                crate::runtime::MinuteBarPhase::Continuous,
                99,
            )],
            "前缀漂移",
        ),
        ("乱序", vec![], vec![second, first], "严格递增"),
        ("重复", vec![], vec![first, first], "重复"),
    ];
    for (name, old, view, expected) in cases {
        let mut public = minute_public_view();
        public.minute_bars = std::sync::Arc::new(view);
        let error = super::runtime_mirror::prepare_runtime_minute_tail_for_test(
            TEST_STOCK,
            &public,
            &[],
            &old,
        )
        .unwrap_err();
        assert!(
            error.contains(expected),
            "{name} 应报告 {expected}，实际：{error}"
        );
    }
}

#[test]
fn minute_mirror_static_refresh_keeps_both_nonempty_prefix_vectors() {
    let mut game = minute_mirror_fixture_with_suffix();
    reserve_minute_storage(&mut game);
    let mut driver = game.runtime_driver.take().unwrap().into_inner().unwrap();
    let view = driver.world_public_views()[0].clone();
    let expected_closes: Vec<_> = view
        .minute_closes
        .iter()
        .map(|(minute, close)| MarketMinuteClose {
            absolute_trading_minute: *minute,
            close: Money::from_cents((*close).max(1)),
        })
        .collect();
    let expected_bars = view.minute_bars.as_ref().clone();
    let old_closes = game.state.market_minute_closes[&TEST_STOCK].clone();
    let old_bars = game.state.market_minute_bars[&TEST_STOCK].clone();
    assert!(!old_closes.is_empty() && !old_bars.is_empty());
    assert_eq!(expected_closes[..old_closes.len()], old_closes);
    assert_eq!(expected_bars[..old_bars.len()], old_bars);
    assert!(expected_closes.len() > old_closes.len());
    assert!(expected_bars.len() > old_bars.len());
    let before_closes = record_minute_identities(&game.state.market_minute_closes);
    let before_bars = record_bar_identities(&game.state.market_minute_bars);

    let input = driver.prepare_flush_driver_projection(&game).unwrap();
    assert!(input.static_read.as_ref().unwrap().refresh_market);
    let prepared = game
        .prepare_runtime_mirror(&mut driver, input, game.tick())
        .unwrap();
    let ack = game
        .validate_runtime_mirror_source(&driver, &prepared)
        .unwrap();
    game.install_runtime_mirror(&mut driver, prepared);
    driver.ack_prepared_mirror(ack);

    let after_closes = record_minute_identities(&game.state.market_minute_closes);
    let after_bars = record_bar_identities(&game.state.market_minute_bars);
    assert_minute_refresh(
        &before_closes[&TEST_STOCK],
        &after_closes[&TEST_STOCK],
        &expected_closes,
        &old_closes,
    );
    assert_minute_refresh(
        &before_bars[&TEST_STOCK],
        &after_bars[&TEST_STOCK],
        &expected_bars,
        &old_bars,
    );
}

fn assert_minute_refresh<T: Clone + std::fmt::Debug + PartialEq>(
    before: &VecIdentity<T>,
    after: &VecIdentity<T>,
    expected: &[T],
    old: &[T],
) {
    assert_eq!(after.ptr, before.ptr);
    assert_eq!(after.capacity, before.capacity);
    assert_eq!(after.len, expected.len());
    assert_eq!(&after.content[..old.len()], old);
    assert_eq!(&after.content, expected);
}

#[test]
fn minute_mirror_failed_refresh_preserves_tables_cursor_and_cache() {
    let mut game = minute_mirror_fixture_with_suffix();
    reserve_minute_storage(&mut game);
    let mut driver = game.runtime_driver.take().unwrap().into_inner().unwrap();
    let before_closes = record_minute_identities(&game.state.market_minute_closes);
    let before_bars = record_bar_identities(&game.state.market_minute_bars);
    let cache_before = driver.administrative_cache_snapshot_for_test();
    let save_before = serde_json::to_value(game.save().unwrap()).unwrap();
    let input = driver.prepare_flush_driver_projection(&game).unwrap();
    let view = driver.world_public_views()[0].clone();
    assert!(view.minute_closes.len() > before_closes[&TEST_STOCK].len);
    assert!(view.minute_bars.len() > before_bars[&TEST_STOCK].len);

    game.runtime_install_failure = true;
    let error = match game.prepare_runtime_mirror(&mut driver, input, game.tick()) {
        Ok(_) => panic!("注入失败必须拒绝分钟镜像 candidate"),
        Err(error) => error,
    };
    assert_eq!(error, "安装失败注入（私有镜像 candidate 校验失败）");

    assert_eq!(
        record_minute_identities(&game.state.market_minute_closes),
        before_closes
    );
    assert_eq!(
        record_bar_identities(&game.state.market_minute_bars),
        before_bars
    );
    assert_eq!(
        driver.administrative_cache_snapshot_for_test(),
        cache_before
    );
    assert_eq!(
        serde_json::to_value(game.save().unwrap()).unwrap(),
        save_before
    );
}

#[test]
fn minute_mirror_successful_refresh_save_matches_legacy_full_replacement() {
    let mut game = minute_mirror_fixture_with_suffix();
    let mut driver = game.runtime_driver.take().unwrap().into_inner().unwrap();
    let view = driver.world_public_views()[0].clone();
    let full_closes: BTreeMap<_, _> = [(
        TEST_STOCK,
        view.minute_closes
            .iter()
            .map(|(minute, close)| MarketMinuteClose {
                absolute_trading_minute: *minute,
                close: Money::from_cents((*close).max(1)),
            })
            .collect(),
    )]
    .into_iter()
    .collect();
    let full_bars = BTreeMap::from([(TEST_STOCK, view.minute_bars.as_ref().clone())]);
    let input = driver.prepare_flush_driver_projection(&game).unwrap();
    let prepared = game
        .prepare_runtime_mirror(&mut driver, input, game.tick())
        .unwrap();
    let ack = game
        .validate_runtime_mirror_source(&driver, &prepared)
        .unwrap();
    game.install_runtime_mirror(&mut driver, prepared);
    driver.ack_prepared_mirror(ack);

    let installed = serde_json::to_value(game.save().unwrap()).unwrap();
    let mut legacy = game.save().unwrap();
    legacy.market_minute_closes = full_closes;
    legacy.market_minute_bars = full_bars;
    assert_eq!(installed, serde_json::to_value(legacy).unwrap());
}

#[test]
fn minute_mirror_rejects_capacity_overflow() {
    let add_error = super::runtime_mirror::checked_minute_append_bytes_for_test::<u64>(
        TEST_STOCK,
        "closes",
        usize::MAX - 1,
        usize::MAX,
    )
    .unwrap_err();
    assert!(add_error.contains("溢出"), "{add_error}");
    let mul_error = super::runtime_mirror::checked_minute_append_bytes_for_test::<u64>(
        TEST_STOCK,
        "bars",
        isize::MAX as usize,
        isize::MAX as usize,
    )
    .unwrap_err();
    assert!(mul_error.contains("容量溢出"), "{mul_error}");
}

#[test]
fn minute_mirror_cross_day_clear_then_next_day_append_and_save_restore_append() {
    let mut game = minute_mirror_fixture();
    reserve_minute_storage(&mut game);
    let day1 = game.day();

    // 推进到下一交易日，触发真实日结 Clear。
    for _ in game.tick()..MINUTE_FIXTURE_TICKS_PER_DAY {
        game.step_via_runtime().unwrap();
    }
    assert_eq!(game.day(), day1 + 1);
    game.end_civil_day().unwrap();
    let cleared_closes = record_minute_identities(&game.state.market_minute_closes);
    let cleared_bars = record_bar_identities(&game.state.market_minute_bars);
    assert_eq!(cleared_closes[&TEST_STOCK].len, 0);
    assert_eq!(cleared_bars[&TEST_STOCK].len, 0);

    // 下一交易日首拍挂单、连续竞价首拍撮合成交，验证从空 Vec 原地 Append 且指针/容量保持。
    game.enqueue_player_intent(
        SELLER,
        Intent::PlaceLimit {
            code: TEST_STOCK,
            side: crate::Side::Sell,
            price: crate::LimitPrice::Fixed(Money::from_cents(995)),
            qty: 100,
        },
    )
    .unwrap();
    assert!(game
        .step_via_runtime()
        .unwrap()
        .iter()
        .any(|event| matches!(event, Event::OrderAccepted { .. })));
    game.enqueue_player_intent(
        BUYER,
        Intent::PlaceLimit {
            code: TEST_STOCK,
            side: crate::Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(995)),
            qty: 100,
        },
    )
    .unwrap();
    assert!(game
        .step_via_runtime()
        .unwrap()
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));

    let day2_closes = record_minute_identities(&game.state.market_minute_closes);
    let day2_bars = record_bar_identities(&game.state.market_minute_bars);
    assert!(!day2_closes[&TEST_STOCK].content.is_empty());
    assert!(!day2_bars[&TEST_STOCK].content.is_empty());
    assert_eq!(
        day2_closes[&TEST_STOCK].ptr,
        cleared_closes[&TEST_STOCK].ptr
    );
    assert_eq!(
        day2_closes[&TEST_STOCK].capacity,
        cleared_closes[&TEST_STOCK].capacity
    );
    assert_eq!(day2_bars[&TEST_STOCK].ptr, cleared_bars[&TEST_STOCK].ptr);
    assert_eq!(
        day2_bars[&TEST_STOCK].capacity,
        cleared_bars[&TEST_STOCK].capacity
    );

    // 跨日 save/restore 后再推进至第 3 日 Clear 并继续 Append。
    let saved = game.save().unwrap();
    let mut restored = GameSession::restore(&saved).unwrap();
    reserve_minute_storage(&mut restored);
    let restored_before_closes = record_minute_identities(&restored.state.market_minute_closes);
    let restored_before_bars = record_bar_identities(&restored.state.market_minute_bars);

    let day2 = restored.day();
    while restored.day() == day2 {
        restored.step_via_runtime().unwrap();
    }
    assert_eq!(restored.day(), day2 + 1);
    restored.end_civil_day().unwrap();
    let day3_cleared_closes = record_minute_identities(&restored.state.market_minute_closes);
    let day3_cleared_bars = record_bar_identities(&restored.state.market_minute_bars);
    assert_eq!(day3_cleared_closes[&TEST_STOCK].len, 0);
    assert_eq!(day3_cleared_bars[&TEST_STOCK].len, 0);
    assert_eq!(
        day3_cleared_closes[&TEST_STOCK].ptr,
        restored_before_closes[&TEST_STOCK].ptr
    );
    assert_eq!(
        day3_cleared_closes[&TEST_STOCK].capacity,
        restored_before_closes[&TEST_STOCK].capacity
    );
    assert_eq!(
        day3_cleared_bars[&TEST_STOCK].ptr,
        restored_before_bars[&TEST_STOCK].ptr
    );
    assert_eq!(
        day3_cleared_bars[&TEST_STOCK].capacity,
        restored_before_bars[&TEST_STOCK].capacity
    );

    restored
        .enqueue_player_intent(
            BUYER,
            Intent::PlaceLimit {
                code: TEST_STOCK,
                side: crate::Side::Sell,
                price: crate::LimitPrice::Fixed(Money::from_cents(995)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(restored
        .step_via_runtime()
        .unwrap()
        .iter()
        .any(|event| matches!(event, Event::OrderAccepted { .. })));
    restored
        .enqueue_player_intent(
            SELLER,
            Intent::PlaceLimit {
                code: TEST_STOCK,
                side: crate::Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(995)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(restored
        .step_via_runtime()
        .unwrap()
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));

    let day3_appended_closes = record_minute_identities(&restored.state.market_minute_closes);
    let day3_appended_bars = record_bar_identities(&restored.state.market_minute_bars);
    assert!(!day3_appended_closes[&TEST_STOCK].content.is_empty());
    assert!(!day3_appended_bars[&TEST_STOCK].content.is_empty());
    assert_eq!(
        day3_appended_closes[&TEST_STOCK].ptr,
        day3_cleared_closes[&TEST_STOCK].ptr
    );
    assert_eq!(
        day3_appended_closes[&TEST_STOCK].capacity,
        day3_cleared_closes[&TEST_STOCK].capacity
    );
    assert_eq!(
        day3_appended_bars[&TEST_STOCK].ptr,
        day3_cleared_bars[&TEST_STOCK].ptr
    );
    assert_eq!(
        day3_appended_bars[&TEST_STOCK].capacity,
        day3_cleared_bars[&TEST_STOCK].capacity
    );
}

#[test]
fn minute_mirror_multi_stock_second_stock_error_rolls_back_atomically() {
    let mut setup = super::npc_working_quote_tests::quote_setup(1);
    setup.start_date = crate::calendar::CivilDate::from_ymd(2026, 1, 5).unwrap();
    setup.ticks_per_day = 240;
    setup.closing_auction_ticks = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 0;
    setup.npcs.hot_count = 0;
    let mut second_stock = setup.stocks[0].clone();
    second_stock.code = crate::StockCode("600101".into());
    second_stock.exchange = crate::StockExchange::Shanghai;
    setup.stocks.push(second_stock);

    let mut game = GameSession::new(setup, 7).unwrap();
    let second = StockId(1);
    let member = game
        .join_market(
            crate::session::OpaqueSubjectId::new("minute-mirror-multi-seller".to_owned()).unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(member.account_id, SELLER);
    game.state
        .accounts
        .get_mut(&SELLER)
        .unwrap()
        .fixture_set_positions(BTreeMap::from([
            (
                TEST_STOCK,
                crate::account::Position::from_restored_parts(200, 0, 199_000, 0),
            ),
            (
                second,
                crate::account::Position::from_restored_parts(200, 0, 199_000, 0),
            ),
        ]));

    for stock in [TEST_STOCK, second] {
        game.enqueue_player_intent(
            SELLER,
            Intent::PlaceLimit {
                code: stock,
                side: crate::Side::Sell,
                price: crate::LimitPrice::Fixed(Money::from_cents(995)),
                qty: 100,
            },
        )
        .unwrap();
    }
    game.step_via_runtime().unwrap();
    for stock in [TEST_STOCK, second] {
        game.enqueue_player_intent(
            BUYER,
            Intent::PlaceLimit {
                code: stock,
                side: crate::Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(995)),
                qty: 100,
            },
        )
        .unwrap();
    }
    assert!(game
        .step_via_runtime()
        .unwrap()
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));

    reserve_minute_storage(&mut game);
    // 让第 1 只股票处于待追加状态（清空），第 2 只股票制造前缀漂移错误。
    game.state
        .market_minute_closes
        .get_mut(&TEST_STOCK)
        .unwrap()
        .clear();
    game.state
        .market_minute_bars
        .get_mut(&TEST_STOCK)
        .unwrap()
        .clear();
    game.state.market_minute_closes.get_mut(&second).unwrap()[0].close = Money::from_cents(1234);

    let mut driver = game.runtime_driver.take().unwrap().into_inner().unwrap();
    let before_closes = record_minute_identities(&game.state.market_minute_closes);
    let before_bars = record_bar_identities(&game.state.market_minute_bars);
    let cache_before = driver.administrative_cache_snapshot_for_test();
    let input = driver.prepare_flush_driver_projection(&game).unwrap();

    let error = match game.prepare_runtime_mirror(&mut driver, input, game.tick()) {
        Ok(_) => panic!("第 2 只股票前缀漂移必须拒绝整批镜像准备"),
        Err(error) => error,
    };
    assert!(error.contains("前缀漂移"), "实际错误：{error}");
    assert_eq!(
        record_minute_identities(&game.state.market_minute_closes),
        before_closes,
        "第 2 只股票报错时，第 1 只股票的分钟 closes 也不得被部分修改"
    );
    assert_eq!(
        record_bar_identities(&game.state.market_minute_bars),
        before_bars,
        "第 2 只股票报错时，第 1 只股票的分钟 bars 也不得被部分修改"
    );
    assert_eq!(
        driver.administrative_cache_snapshot_for_test(),
        cache_before
    );
}

#[test]
fn 同一分钟的后续成交更新末根而不重复追加() {
    let mut game = first_continuous_trade(14_401);
    assert!(game.state.market_minute_closes[&TEST_STOCK].is_empty());
    let first = game.state.market_minute_bars[&TEST_STOCK][0];
    for (account, side) in [(SELLER, crate::Side::Sell), (BUYER, crate::Side::Buy)] {
        game.enqueue_player_intent(
            account,
            Intent::PlaceLimit {
                code: TEST_STOCK,
                side,
                price: crate::LimitPrice::Fixed(Money::from_cents(996)),
                qty: 100,
            },
        )
        .unwrap();
    }
    let events = game.step_via_runtime().unwrap();
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));
    let bars = &game.state.market_minute_bars[&TEST_STOCK];
    assert_eq!(bars.len(), 1);
    assert_eq!(bars[0].minute_of_day, first.minute_of_day);
    assert_eq!(bars[0].open, first.open);
    assert_eq!(bars[0].low, first.low);
    assert_eq!(bars[0].high, Money::from_cents(996));
    assert_eq!(bars[0].close, Money::from_cents(996));
    assert_eq!(bars[0].volume_shares, 200);
    assert_eq!(bars[0].turnover_cents, (995 + 996) * 100);
    assert_eq!(bars[0].trade_count, 2);
}

#[test]
fn 同步跨分钟时仅旧末根可以增长() {
    let mut view = minute_public_view();
    let phase = crate::runtime::MinuteBarPhase::Continuous;
    let first = minute_bar(570, phase, 100);
    let mut current = vec![first];
    crate::runtime::minute_bar_apply(&mut current, 570, phase, Money::from_cents(994), 100)
        .unwrap();
    let next = minute_bar(571, phase, 100);
    current.push(next);
    view.minute_bars = std::sync::Arc::new(current);
    let prepare = |old: &[crate::runtime::MinuteBarFact]| {
        super::runtime_mirror::prepare_runtime_minute_tail_for_test(TEST_STOCK, &view, &[], old)
    };
    let (_, changed) = prepare(&[first]).unwrap().unwrap();
    assert_eq!(changed, *view.minute_bars);
    assert!(prepare(&[first, next]).unwrap_err().contains("前缀漂移"));
}
