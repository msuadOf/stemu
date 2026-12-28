use super::*;
use crate::orderbook::Side;

fn b2_session(start: &str) -> GameSession {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.start_date = crate::CivilDate::from_iso(start).unwrap();
    setup.ticks_per_day = 3;
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 1;
    setup.stocks[0].float_shares = 1_000;
    GameSession::new(setup, 71).unwrap()
}

fn execute_buy(session: &mut GameSession) {
    let code = crate::StockId(0);
    let mut events = Vec::new();
    session.seed_order_for_test(
        AccountId(1),
        crate::Intent::PlaceLimit {
            code,
            side: Side::Sell,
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
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1005)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(session
        .step()
        .expect("首步成交")
        .iter()
        .any(|e| matches!(e, crate::Event::Trade { .. })));
}

fn date(s: &str) -> crate::calendar::CivilDate {
    crate::calendar::CivilDate::from_iso(s).unwrap()
}

/// 三自然日局：1/2（周三）成交、1/3（周四）无成交、1/4（周五）无成交
/// ——各日 end_civil_day；查询窗 2029-12-31..2030-01-06 覆盖五态。
fn three_day_session() -> GameSession {
    let mut session = b2_session("2030-01-02");
    execute_buy(&mut session);
    for _ in 0..2 {
        session.step().unwrap();
    }
    session.end_civil_day().unwrap();
    for _ in 0..3 {
        session.step().unwrap();
    }
    session.end_civil_day().unwrap();
    for _ in 0..3 {
        session.step().unwrap();
    }
    session.end_civil_day().unwrap();
    // 1/5（周五）无 tick 直接结（开市零成交）；1/6（周六）休市结。
    session.end_civil_day().unwrap();
    session.end_civil_day().unwrap();
    session
}

#[test]
fn all_five_availabilities_appear_with_stable_pagination_and_cursors() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let session = three_day_session();
    let mut request = MarketHistoryRequest {
        stock: crate::StockId(0),
        date_from: date("2029-12-31"),
        date_to: date("2030-01-07"),
        after: None,
        page_size: 3,
    };
    let mut entries = Vec::new();
    let mut pages = 0;
    loop {
        let page = session.market_history_page(&request).unwrap();
        pages += 1;
        assert!(pages <= 4, "分页必须收敛");
        entries.extend(page.entries.iter().map(|e| (e.date, e.availability)));
        match page.next_cursor {
            Some(cursor) => request.after = Some(cursor),
            None => break,
        }
    }
    assert_eq!(entries.len(), 8, "八自然日全覆盖（含元旦）");
    let states: Vec<_> = entries.iter().map(|(_, a)| *a).collect();
    assert_eq!(
        states[0],
        MarketHistoryAvailability::BeforeStart,
        "2029-12-31 早于开局"
    );
    assert_eq!(
        states[1],
        MarketHistoryAvailability::BeforeStart,
        "2030-01-01 元旦仍在开局前"
    );
    assert_eq!(states[2], MarketHistoryAvailability::Traded, "1/2 有成交");
    assert_eq!(
        states[3],
        MarketHistoryAvailability::NoTrades,
        "1/3 开市零成交"
    );
    assert_eq!(
        states[4],
        MarketHistoryAvailability::NoTrades,
        "1/4 开市零成交"
    );
    assert_eq!(states[5], MarketHistoryAvailability::Closed, "1/5 周六休市");
    assert_eq!(states[6], MarketHistoryAvailability::Closed, "1/6 周日休市");
    assert_eq!(states[7], MarketHistoryAvailability::NotEnded, "1/7 未结束");
    assert!(
        entries.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "严格日序"
    );
    // settled_through 权威值（至 1/6 已结）。
    let page = session.market_history_page(&request).unwrap();
    assert_eq!(page.settled_through, Some(date("2030-01-06")));
    // 完成日仅返回日 K；有成交状态不依赖已丢弃的分钟序列。
    let traded = session
        .market_history_page(&MarketHistoryRequest {
            stock: crate::StockId(0),
            date_from: date("2030-01-02"),
            date_to: date("2030-01-02"),
            after: None,
            page_size: 1,
        })
        .unwrap();
    assert!(page.entries.iter().all(|entry| entry.bars.is_empty()));
    let candle = traded.entries[0].daily_candle.as_ref().unwrap();
    assert_eq!(candle.volume, 100);
    assert_eq!(candle.trade_stats.as_ref().unwrap().turnover_cents, 100_000);
}

#[test]
fn market_history_reads_recorded_only_by_for_variants_and_personal_never() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = three_day_session();
    let stock = crate::StockId(0);
    let request = MarketHistoryRequest {
        stock,
        date_from: date("2030-01-02"),
        date_to: date("2030-01-03"),
        after: None,
        page_size: 2,
    };
    let before = session.state.history_reads.to_map();
    session.market_history_page(&request).unwrap();
    assert_eq!(session.state.history_reads.to_map(), before, "纯查询不记");
    session
        .query_market_history_for(AccountId(0), &request)
        .unwrap();
    assert_eq!(
        session.state.history_reads[&AccountId(0)].stocks[&stock].read_count,
        1,
        "query_for 记请求账户"
    );
    assert!(
        session.state.history_reads[&AccountId(1)].stocks.is_empty(),
        "不记他人"
    );
    let current = CurrentMinuteHistoryRequest { stock };
    session
        .query_current_minute_history_for(AccountId(0), &current)
        .unwrap();
    assert_eq!(
        session.state.history_reads[&AccountId(0)].stocks[&stock].read_count,
        2,
        "current_for 同记"
    );
    session.current_minute_history(&current).unwrap();
    assert_eq!(
        session.state.history_reads[&AccountId(0)].stocks[&stock].read_count,
        2,
        "current 纯查询不记"
    );
    let personal = session
        .query_personal_trade_history(
            AccountId(0),
            PersonalTradeHistoryRequest {
                date_from: date("2030-01-02"),
                date_to: date("2030-01-04"),
                stock: None,
                side: None,
                before_receipt: None,
                as_of_receipt: None,
                page_size: 10,
            },
        )
        .unwrap();
    assert_eq!(personal.confirmations.len(), 1, "成交一笔一腿");
    assert_eq!(
        session.state.history_reads[&AccountId(0)].stocks[&stock].read_count,
        2,
        "个人查询不记 history_reads"
    );
    // 无效请求不记（权限先行）。
    assert!(matches!(
        session.query_market_history_for(AccountId(99), &request),
        Err(SessionError::UnknownHistoryAccount(_))
    ));
    assert_eq!(
        session.state.history_reads[&AccountId(0)].stocks[&stock].read_count,
        2
    );
}

#[test]
fn personal_pagination_snapshots_new_fills_and_boundaries() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    execute_buy(&mut session);
    execute_buy(&mut session);
    session.step().unwrap();
    session.end_civil_day().expect("完成第一自然日并推进日期");
    let request = || PersonalTradeHistoryRequest {
        date_from: date("2030-01-02"),
        date_to: date("2030-01-03"),
        stock: None,
        side: None,
        before_receipt: None,
        as_of_receipt: None,
        page_size: 1,
    };
    let first = session
        .query_personal_trade_history(AccountId(0), request())
        .unwrap();
    assert_eq!(first.confirmations.len(), 1, "页大小 1");
    assert_eq!(
        first.current_date,
        date("2030-01-03"),
        "分页发生在真实civil推进后"
    );
    let second = session
        .query_personal_trade_history(
            AccountId(0),
            PersonalTradeHistoryRequest {
                before_receipt: first.next_cursor,
                as_of_receipt: Some(first.as_of_receipt),
                ..request()
            },
        )
        .unwrap();
    assert_eq!(second.confirmations.len(), 1, "第二页一条");
    assert_eq!(
        second.as_of_receipt, first.as_of_receipt,
        "分页沿用同一快照水位"
    );
    assert_eq!(second.next_cursor, None, "两腿恰尽");
    assert!(
        first.confirmations[0].receipt_id > second.confirmations[0].receipt_id,
        "降序分页"
    );
    // 读己之写快照：as_of 之后的新成交不入旧窗。
    let frozen = first.as_of_receipt;
    execute_buy(&mut session);
    assert_eq!(
        session.civil_date(),
        date("2030-01-03"),
        "新成交发生在后继自然日"
    );
    let stale = session
        .query_personal_trade_history(
            AccountId(0),
            PersonalTradeHistoryRequest {
                as_of_receipt: Some(frozen),
                ..request()
            },
        )
        .unwrap();
    assert_eq!(stale.confirmations.len(), 1, "旧窗不见新成交");
    assert_eq!(stale.as_of_receipt, frozen, "旧快照游标逐位保持");
    let refreshed = session
        .query_personal_trade_history(AccountId(0), request())
        .unwrap();
    assert_eq!(
        refreshed.confirmations.len(),
        1,
        "新快照当前页仍按页大小截断"
    );
    assert!(
        refreshed.confirmations[0].receipt_id >= frozen.0,
        "跨日新成交进入新快照"
    );
    assert_eq!(refreshed.confirmations[0].civil_date, date("2030-01-03"));
    // 过滤与边界。
    let filtered = session
        .query_personal_trade_history(
            AccountId(0),
            PersonalTradeHistoryRequest {
                side: Some(Side::Buy),
                page_size: 10,
                ..request()
            },
        )
        .unwrap();
    assert!(filtered.confirmations.iter().all(|r| r.side == Side::Buy));
    for invalid in [
        PersonalTradeHistoryRequest {
            page_size: 0,
            ..request()
        },
        PersonalTradeHistoryRequest {
            page_size: 101,
            ..request()
        },
        PersonalTradeHistoryRequest {
            as_of_receipt: Some(TradeHistoryReceiptCursor(u64::MAX)),
            ..request()
        },
    ] {
        assert!(
            session
                .query_personal_trade_history(AccountId(0), invalid)
                .is_err(),
            "参数不合法显式拒绝"
        );
    }
    assert!(matches!(
        session.query_personal_trade_history(AccountId(99), request()),
        Err(SessionError::UnknownHistoryAccount(_))
    ));
    // 空过滤域合法返回空页（NPC 卖方账户按买腿过滤——恒空）。
    let empty = session
        .query_personal_trade_history(
            AccountId(1),
            PersonalTradeHistoryRequest {
                side: Some(Side::Buy),
                ..request()
            },
        )
        .unwrap();
    assert!(empty.confirmations.is_empty());
    assert_eq!(empty.next_cursor, None);
}

#[test]
fn current_minute_history_phase_follows_trading_day_shape() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    execute_buy(&mut session);
    let current = session
        .current_minute_history(&CurrentMinuteHistoryRequest {
            stock: crate::StockId(0),
        })
        .unwrap();
    assert!(current.trading);
    assert_eq!(current.phase, CurrentMinuteHistoryPhase::Continuous);
    assert_eq!(current.bars.len(), 1, "当日桶贯通");
    assert_eq!(current.bars[0].minute_of_day, 570);
    // 休市日局：Closed 相位+空桶。
    let closed = b2_session("2030-01-05");
    let response = closed
        .current_minute_history(&CurrentMinuteHistoryRequest {
            stock: crate::StockId(0),
        })
        .unwrap();
    assert_eq!(response.phase, CurrentMinuteHistoryPhase::Closed);
    assert!(response.bars.is_empty());
    assert!(!response.trading);
}
