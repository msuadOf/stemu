use super::*;
use crate::runtime::publication::RetainedMinuteSession;

/// 静默局（tpd=3、无 NPC 到期）——旧 quiet_session 形态。
fn b2_session(start: &str) -> GameSession {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.start_date = crate::CivilDate::from_iso(start).unwrap();
    setup.ticks_per_day = 3;
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 1;
    // NPC 浮筹（卖种子持仓源——旧 quiet_session 的 float_shares 式）。
    setup.stocks[0].float_shares = 1_000;
    GameSession::new(setup, 71).unwrap()
}

/// 玩家买 100 股成交（seed 挂卖对手盘+玩家限价买——runtime 构造期
/// 迁移形态，首步受理+撮合）。
fn execute_buy(session: &mut GameSession) -> crate::StockId {
    let code = crate::StockId(0);
    let mut events = Vec::new();
    // NPC（AccountId(1)）seed 挂卖 1000×100；玩家（AccountId(0)）限价买。
    session.seed_order_for_test(
        AccountId(1),
        crate::Intent::PlaceLimit {
            code,
            side: crate::orderbook::Side::Sell,
            price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
            qty: 100,
        },
        &mut events,
    );
    session
        .enqueue_player_intent(
            AccountId(0),
            crate::Intent::PlaceLimit {
                code,
                side: crate::orderbook::Side::Buy,
                price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1005)),
                qty: 100,
            },
        )
        .unwrap();
    let step_events = session.step().expect("首步成交");
    assert!(
        step_events
            .iter()
            .any(|e| matches!(e, crate::Event::Trade { .. })),
        "首步必须发生成交（对手盘已 seed）"
    );
    code
}

#[test]
fn trading_day_end_freezes_retained_snapshot_with_candle_agreement() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    let _code = execute_buy(&mut session);
    // 跑满 tpd 步（第 3 步步后 tick=tpd → ends_day 冻结）。
    for _ in 0..2 {
        session.step().unwrap();
    }
    let retained = session.retained_market_days().to_vec();
    assert_eq!(retained.len(), 1, "交易日冻结恰一条（ends_day 段）");
    let day = &retained[0].0;
    assert_eq!(day.date, crate::CivilDate::from_iso("2030-01-02").unwrap());
    let session_0 = day.securities.get(&0).expect("在册证券有条目");
    assert!(session_0.trading, "开市日 trading=true");
    assert_eq!(
        serde_json::to_value(session_0).unwrap()["bars"],
        serde_json::json!([]),
        "已结束交易日不保存分时桶"
    );
    // end_civil_day 不重复补条目（末条==settled）。
    session.end_civil_day().unwrap();
    assert_eq!(
        session.retained_market_days().len(),
        1,
        "交易日不重复补条目"
    );
}

/// 日结保留与活跃分钟源一致的日 K，但不再暴露或写入旧分钟序列。
#[test]
fn traded_day_daily_candle_stats_match_minute_bars() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    let code = execute_buy(&mut session);
    let minute_query = crate::session::CurrentMinuteHistoryRequest { stock: code };
    let live = session.current_minute_history(&minute_query).unwrap();
    assert!(!live.bars.is_empty(), "确实生成了活跃日分钟桶");
    for _ in 0..2 {
        session.step().unwrap();
    }
    session.end_civil_day().unwrap();
    let page = session
        .market_history_page(&crate::session::MarketHistoryRequest {
            stock: code,
            date_from: crate::CivilDate::from_iso("2030-01-02").unwrap(),
            date_to: crate::CivilDate::from_iso("2030-01-02").unwrap(),
            after: None,
            page_size: 7,
        })
        .unwrap();
    assert_eq!(page.entries.len(), 1);
    let entry = &page.entries[0];
    assert_eq!(
        entry.availability,
        crate::session::MarketHistoryAvailability::Traded
    );
    assert!(entry.bars.is_empty(), "已结算开市日不保留分钟桶");
    let candle = entry.daily_candle.as_ref().expect("已结算开市日必有日 K");
    assert_eq!(
        candle.volume,
        live.bars.iter().map(|bar| bar.volume_shares).sum::<u64>()
    );
    let stats = candle
        .trade_stats
        .as_ref()
        .expect("真实成交局日 K 必有成交统计");
    assert_eq!(
        u128::from(stats.turnover_cents),
        live.bars.iter().map(|bar| bar.turnover_cents).sum::<u128>()
    );
    assert_eq!(
        stats.trade_count,
        live.bars.iter().map(|bar| bar.trade_count).sum::<u64>()
    );
    assert_eq!(candle.open, live.bars[0].open);
    assert_eq!(candle.close, live.bars.last().unwrap().close);
    assert_eq!(
        Some(candle.high),
        live.bars.iter().map(|bar| bar.high).max()
    );
    assert_eq!(Some(candle.low), live.bars.iter().map(|bar| bar.low).min());
    let current = session.current_minute_history(&minute_query).unwrap();
    assert_ne!(current.date, live.date, "读到下一交易日");
    assert!(current.bars.is_empty(), "下一交易日不继承上日分钟桶");

    // 模拟旧文件输入。读档只保留日 K，原有文件输入不改写。
    let day_end_save = session.save().unwrap();
    assert!(day_end_save.market_minute_bars.values().all(Vec::is_empty));
    assert!(day_end_save
        .market_minute_closes
        .values()
        .all(Vec::is_empty));
    let mut old = serde_json::to_value(day_end_save).unwrap();
    let legacy_bars = &mut old["retained_market_days"][0]["securities"]["0"]["bars"];
    *legacy_bars = serde_json::to_value(&live.bars).unwrap();
    let saved: crate::SaveSlot = serde_json::from_value(old.clone()).unwrap();
    let restored = GameSession::restore(&saved).unwrap();
    let restored_entry = restored
        .market_history_page(&crate::session::MarketHistoryRequest {
            stock: code,
            date_from: live.date,
            date_to: live.date,
            after: None,
            page_size: 1,
        })
        .unwrap()
        .entries
        .remove(0);
    assert_eq!(&restored_entry, entry, "旧档恢复后的日 K 与成交状态不变");
    let new = serde_json::to_value(restored.save().unwrap()).unwrap();
    assert_eq!(
        new["retained_market_days"][0]["securities"]["0"]["bars"],
        serde_json::json!([])
    );
    assert_ne!(
        old["retained_market_days"][0]["securities"]["0"]["bars"],
        serde_json::json!([])
    );
}

/// W3 接线实证测试的引擎直达等价（web-wasm protocol_tests 的
/// w3_query_surfaces_return_real_traded_data 断言集——ProtocolSession
/// 查询委托属 W3 接线批，此处经 GameSession 原生方法复跑同一实证：
/// 真实跨价成交局四查询面（当日分钟K/交割单/个人历史/保留历史）逐
/// 面出数）。
#[test]
fn w3_query_surfaces_equivalent_real_traded_data() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    let code = execute_buy(&mut session);

    // 面板一：当日分钟K。
    let current = session
        .query_current_minute_history_for(
            AccountId(0),
            &crate::session::CurrentMinuteHistoryRequest { stock: code },
        )
        .unwrap();
    assert!(current.trading);
    assert!(!current.bars.is_empty(), "当日分钟桶含真实成交");

    // 面板二/三：交割单与个人历史同源出数。
    let confirmations = session
        .personal_trade_confirmations(AccountId(0))
        .expect("玩家成交必有买腿 receipt");
    assert!(!confirmations.is_empty());
    let history = session
        .query_personal_trade_history(
            AccountId(0),
            crate::session::PersonalTradeHistoryRequest {
                date_from: crate::CivilDate::from_iso("2030-01-02").unwrap(),
                date_to: crate::CivilDate::from_iso("2030-01-02").unwrap(),
                stock: None,
                side: None,
                before_receipt: None,
                as_of_receipt: None,
                page_size: 100,
            },
        )
        .unwrap();
    assert!(!history.confirmations.is_empty(), "分页查询同源出数");

    // 日结后面板四：保留历史（Traded + 日 K，分钟桶不跨日）。
    for _ in 0..2 {
        session.step().unwrap();
    }
    session.end_civil_day().unwrap();
    let page = session
        .query_market_history_for(
            AccountId(0),
            &crate::session::MarketHistoryRequest {
                stock: code,
                date_from: crate::CivilDate::from_iso("2030-01-02").unwrap(),
                date_to: crate::CivilDate::from_iso("2030-01-02").unwrap(),
                after: None,
                page_size: 7,
            },
        )
        .unwrap();
    assert_eq!(page.entries.len(), 1, "单日范围单条目");
    assert_eq!(
        page.entries[0].availability,
        crate::session::MarketHistoryAvailability::Traded,
        "已结算开市日=Traded"
    );
    assert!(
        page.entries[0].bars.is_empty(),
        "历史行情接口不返回旧分钟桶"
    );
    assert_eq!(page.entries[0].daily_candle.as_ref().unwrap().volume, 100);
}

#[test]
fn closed_civil_day_appends_closed_retained_entry() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    // 休市开局（2030-01-05 周六）：无 tick 直接 end_civil_day。
    let mut session = b2_session("2030-01-05");
    session.end_civil_day().unwrap();
    let retained = session.retained_market_days().to_vec();
    assert_eq!(retained.len(), 1, "休市日补恰一条");

    let day = &retained[0].0;
    assert_eq!(day.date, crate::CivilDate::from_iso("2030-01-05").unwrap());
    let session_0 = day.securities.get(&0).expect("休市日也留证券条目");
    assert!(!session_0.trading, "休市 trading=false");
    assert!(session_0.bars.is_empty(), "休市恒空桶");
    // 发布面同步（generation 递增、retained 原子可见）。
    let published = session
        .runtime_driver_for_test()
        .expect("runtime 在位")
        .lock()
        .expect("锁")
        .publication()
        .load();
    assert_eq!(published.retained.days.len(), 1, "发布面保留链同步");
    // 幂等锚定（复核终核登记 b）：连续推进第二日（1/6 周日）恰加
    // 一条 Closed——1/5 不因二次调用重复（already 幂等）。
    session.end_civil_day().unwrap();
    assert_eq!(
        session.retained_market_days().len(),
        2,
        "连续两休市日恰两条（同日不重复）"
    );
    assert_eq!(
        session.retained_market_days()[1].0.date,
        crate::CivilDate::from_iso("2030-01-06").unwrap()
    );
}

#[test]
fn retained_chain_survives_save_restore_and_continues() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    let _code = execute_buy(&mut session);
    for _ in 0..2 {
        session.step().unwrap();
    }
    session.end_civil_day().unwrap();
    let save = session.save().unwrap();
    let restored = GameSession::restore(&save).unwrap();
    assert_eq!(
        serde_json::to_value(restored.retained_market_days()).unwrap(),
        serde_json::to_value(session.retained_market_days()).unwrap(),
        "保留链 roundtrip 逐位"
    );
    // 第二交易日续冻（链长 2、日期连续）。
    let mut second = restored;
    for _ in 0..3 {
        second.step().unwrap();
    }
    second.end_civil_day().unwrap();
    let chain = second.retained_market_days();
    assert_eq!(chain.len(), 2);
    assert_eq!(
        chain[1].0.date,
        crate::CivilDate::from_iso("2030-01-03").unwrap()
    );
    let _: Option<RetainedMinuteSession> = None;
}
