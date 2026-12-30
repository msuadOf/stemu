//! 用同一份真实日终存档核对本人交割与分页，不依赖 NPC 决策或 actor 内部状态。
#![cfg(feature = "host-parity")]

use std::sync::Arc;

use engine::session::{authority_contract::setup, OpaqueSubjectId, PersonalTradeHistoryRequest};
use engine::{AccountId, GameSession, Intent, LimitPrice, Money, SaveSlot, Side, StockCode};
use stock_market_game_lib::actor::{HistoryQuery, SessionHandles, SessionManager};
use stock_market_game_lib::TauriEventSink;

async fn session() -> Arc<SessionHandles> {
    let app = tauri::test::mock_app();
    let manager = SessionManager::default();
    let id = manager
        .new_session(setup(), 42, TauriEventSink::new(app.handle().clone()))
        .await
        .unwrap();
    manager.remove(&id).await.unwrap()
}

fn request() -> PersonalTradeHistoryRequest {
    let date = setup().start_date;
    PersonalTradeHistoryRequest {
        date_from: date,
        date_to: date,
        stock: None,
        side: None,
        before_receipt: None,
        as_of_receipt: None,
        page_size: 1,
    }
}

/// 对手拥有定向持股，两笔成交各有买卖两腿。本人页只应读到两笔买入。
fn settled_trades() -> SaveSlot {
    let mut market = GameSession::new(setup(), 42).unwrap();
    let seller = market
        .join_market(OpaqueSubjectId::new("seller".into()).unwrap(), false)
        .unwrap()
        .account_id;
    let mut stock = setup().stocks.remove(0);
    stock.code = StockCode("605901".into());
    let code = market.list_stock(stock, &[(seller, 300)]).unwrap();
    for qty in [100, 200] {
        for (account, side) in [(seller, Side::Sell), (AccountId(0), Side::Buy)] {
            market
                .enqueue_player_intent(
                    account,
                    Intent::PlaceLimit {
                        code,
                        side,
                        price: LimitPrice::Fixed(Money::from_cents(1000)),
                        qty,
                    },
                )
                .unwrap();
        }
    }
    for _ in 0..setup().ticks_per_day {
        market.step().unwrap();
    }
    market.end_civil_day().unwrap();
    market.save().unwrap()
}

#[tokio::test]
async fn wire_query_after_restore_is_bound_to_current_generation_and_local_owner() {
    let host = session().await;
    let restored = host.restore(1, settled_trades()).await.unwrap();
    assert_eq!(restored.generation, "2");
    let query = || HistoryQuery::PersonalTradeHistory(request());
    let stale = host.host_history_query(1, query()).await.unwrap_err();
    assert_eq!(stale, "STALE_SESSION_GENERATION");
    let page = host.host_history_query(2, query()).await.unwrap();
    assert_eq!(page.generation, "2");
    let first = &page.value["confirmations"][0];
    assert_eq!(first["quantity_shares"], 200);
    assert_eq!(first["side"], "Buy");
    assert_eq!(first["price_cents"], "1000");
    assert_eq!(first["gross_cents"], "200000");
    assert_eq!(page.value["next_cursor"], first["receipt_id"]);
    host.shutdown().await.unwrap();
}

async fn same_page(
    host: &SessionHandles,
    generation: u64,
    request: PersonalTradeHistoryRequest,
) -> engine::session::PersonalTradeHistoryPage {
    let wire = host
        .host_history_query(
            generation,
            HistoryQuery::PersonalTradeHistory(request.clone()),
        )
        .await
        .unwrap();
    let slot = host.save(generation, None).await.unwrap();
    let native = GameSession::restore(&slot)
        .unwrap()
        .query_personal_trade_history(AccountId(0), request)
        .unwrap();
    assert_eq!(generation.to_string(), wire.generation);
    assert_eq!(serde_json::to_value(&native).unwrap(), wire.value);
    native
}

#[tokio::test]
async fn native_pages_keep_both_receipts_in_order_with_the_same_fees_and_cursor_as_wire() {
    let host = session().await;
    host.restore(1, settled_trades()).await.unwrap();
    let first = same_page(&host, 2, request()).await;
    let second = same_page(
        &host,
        2,
        PersonalTradeHistoryRequest {
            before_receipt: first.next_cursor,
            as_of_receipt: Some(first.as_of_receipt),
            ..request()
        },
    )
    .await;
    assert_eq!(first.confirmations.len(), 1);
    assert_eq!(second.confirmations.len(), 1);
    assert_eq!(first.confirmations[0].quantity_shares, 200);
    assert_eq!(second.confirmations[0].quantity_shares, 100);
    assert!(first.confirmations[0].receipt_id > second.confirmations[0].receipt_id);
    assert_eq!(first.as_of_receipt, second.as_of_receipt);
    assert_eq!(second.next_cursor, None);
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn seller_receipts_are_private_even_when_filtering_by_side() {
    let host = session().await;
    host.restore(1, settled_trades()).await.unwrap();
    let sales = same_page(
        &host,
        2,
        PersonalTradeHistoryRequest {
            side: Some(Side::Sell),
            ..request()
        },
    )
    .await;
    assert!(sales.confirmations.is_empty());
    assert_eq!(sales.next_cursor, None);
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn stale_generation_wins_over_invalid_request() {
    let host = session().await;
    let invalid = PersonalTradeHistoryRequest {
        page_size: 0,
        ..request()
    };
    for generation in [0, 1] {
        let wire = host
            .host_history_query(
                generation,
                HistoryQuery::PersonalTradeHistory(invalid.clone()),
            )
            .await
            .unwrap_err();
        if generation == 0 {
            assert_eq!(wire, "STALE_SESSION_GENERATION");
        } else {
            let error = GameSession::new(setup(), 42)
                .unwrap()
                .query_personal_trade_history(AccountId(0), invalid.clone())
                .unwrap_err();
            assert_eq!(wire, error.to_string());
            assert!(wire.contains("1262"));
        }
    }
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn closed_session_does_not_return_an_empty_page() {
    let host = session().await;
    host.shutdown().await.unwrap();
    let closed = host
        .host_history_query(1, HistoryQuery::PersonalTradeHistory(request()))
        .await
        .unwrap_err();
    assert_eq!(closed, "actor 已关闭");
}

#[tokio::test]
async fn wire_clients_do_not_materialize_local_trade_rows() {
    let host = session().await;
    let slot = settled_trades();
    assert_eq!(slot.personal_trade_confirmations[&AccountId(0)].len(), 2);
    let restored = host.restore(1, slot).await.unwrap();
    let baseline = host.query_baseline(2).await.unwrap();
    for cut in [restored, baseline] {
        assert!(serde_json::to_value(&cut)
            .unwrap()
            .get("recent_trades")
            .is_none());
    }
    let saved = host.save(2, None).await.unwrap();
    assert_eq!(saved.personal_trade_confirmations[&AccountId(0)].len(), 2);
    host.shutdown().await.unwrap();
}
