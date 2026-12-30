//! 用同一份真实日终存档核对本人交割与分页，不依赖 NPC 决策或 actor 内部状态。
#![cfg(feature = "host-parity")]

use std::sync::Arc;

use engine::session::{authority_contract::setup, OpaqueSubjectId, PersonalTradeHistoryRequest};
use engine::{AccountId, GameSession, Intent, LimitPrice, Money, SaveSlot, Side, StockCode};
use native_host::actor::{HistoryQuery, SessionHandles, SessionManager};
use native_host::MemoryEventSink;

async fn session() -> Arc<SessionHandles> {
    let manager = SessionManager::default();
    let id = manager
        .new_session(setup(), 42, MemoryEventSink::new())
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
