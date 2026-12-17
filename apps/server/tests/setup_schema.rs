//! Server 初始化设置 Schema HTTP 契约测试：
//! 验证 GET /api/setup-schema 与 POST /api/setup-resolve（合法解析 + 非法字段级拒绝）。

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use engine::setup_schema::{SetupFieldValue, SetupSchema, SetupValidationError};
use std::collections::BTreeMap;
use tower::ServiceExt;

fn sample_setup_json() -> serde_json::Value {
    serde_json::json!({
        "stocks": [
            { "code": "600101", "exchange": "Shanghai", "initial_price": "1120", "category": "MainBoard", "limit_pct": 0.1, "tick": "1", "total_shares": "8928571429", "float_shares": 3571428571u64 },
            { "code": "002156", "exchange": "Shenzhen", "initial_price": "2735", "category": "MainBoard", "limit_pct": 0.1, "tick": "1", "total_shares": "2925045704", "float_shares": 2047531993u64 },
            { "code": "300260", "exchange": "Shenzhen", "initial_price": "3680", "category": "ChiNext", "limit_pct": 0.2, "tick": "1", "total_shares": "815217391", "float_shares": 611413043u64 },
            { "code": "600610", "exchange": "Shanghai", "initial_price": "755", "category": "MainBoard", "limit_pct": 0.1, "tick": "1", "total_shares": "1059602649", "float_shares": 847682119u64 },
            { "code": "000812", "exchange": "Shenzhen", "initial_price": "285", "category": "StMainBoard", "limit_pct": 0.1, "tick": "1", "total_shares": "1052631579", "float_shares": 842105263u64 }
        ],
        "npcs": { "retail_count": 10, "inst_count": 2, "hot_count": 1, "retail_cash_median": "200000000" },
        "config": { "commission_rate": 0.00025, "commission_min": "500", "stamp_tax_rate": 0.0005, "default_limit": 0.1, "st_limit": 0.1, "price_cage_enabled": false, "lot_size": 100, "starting_cash": "1000000000000" },
        "strategy_params": {
            "retail": { "arrival_rate": 0.55, "order_size_mean": 2000, "chase_prob": 0.4 },
            "inst": { "margin": 0.02, "order_size": 50000 },
            "hot": { "lookback": 20, "trend_threshold": 0.03, "order_size": 30000 }
        },
        "ticks_per_day": 15300,
        "auction_ticks": 900,
        "closing_auction_ticks": 180,
        "history_len": 20,
        "t1_enabled": true,
        "float_allocation": { "between_kinds": "Random", "within_kind": "Random" },
        "start_date": "2030-01-01",
        "simulation_policy_id": engine::SIMULATION_POLICY_ID
    })
}

#[tokio::test]
async fn setup_schema_and_resolve_endpoints_enforce_backend_contract() {
    let db = native_store::NativeDatabase::open_in_memory().expect("in-memory db");
    let app = server::app_router_with_manager(server::actor::SessionManager::with_database(db));

    // 1. GET /api/setup-schema
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/setup-schema")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let schema: SetupSchema = serde_json::from_slice(&bytes).expect("合法 SetupSchema JSON");
    assert_eq!(
        schema.schema_version,
        engine::setup_schema::SETUP_SCHEMA_VERSION
    );
    assert!(!schema.groups.is_empty());

    // 2. POST /api/setup-resolve（合法配置：1 分钟粒度 + 宽基 ETF）
    let mut values: BTreeMap<String, SetupFieldValue> =
        engine::setup_schema::default_setup_values(&schema);
    values.insert(
        "tick_granularity".to_owned(),
        SetupFieldValue::String("1m".to_owned()),
    );
    values.insert("etf.enabled".to_owned(), SetupFieldValue::Bool(true));

    let resolve_body = serde_json::json!({
        "base_setup": sample_setup_json(),
        "values": values,
    });
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/setup-resolve")
                .header("content-type", "application/json")
                .body(Body::from(resolve_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let resolved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(resolved["setup"]["ticks_per_day"], 255);
    assert_eq!(resolved["setup"]["etf_market"]["etf_code"], "510300");

    // 3. POST /api/setup-resolve（非法字段级拒绝）
    values.insert(
        "start_date".to_owned(),
        SetupFieldValue::String("2030-02-30".to_owned()),
    );
    let invalid_body = serde_json::json!({
        "base_setup": sample_setup_json(),
        "values": values,
    });
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/setup-resolve")
                .header("content-type", "application/json")
                .body(Body::from(invalid_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let err: SetupValidationError = serde_json::from_slice(&bytes).unwrap();
    assert!(err.field_errors.contains_key("start_date"));
}
