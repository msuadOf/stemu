//! apps/server —— Axum 后端 crate。
//!
//! 本文件提供可测试的 router 工厂（`app_router` / `app_router_with_manager`）与 tracing 初始化，
//! 把"构建路由"与"启动服务"分离，便于集成测试在不绑定端口的前提下黑盒验证契约。
//!
//! 复用 engine（Rust-to-Rust 直接 rlib 依赖，不经 FFI/WASM）：
//!   engine::{GameSession, SessionSetup, Intent, Snapshot, Event, AccountId, SessionError}
//!
//! 多线程模型（ADR-0005 §5，actor-per-session、无锁、契合 engine `Send`）：
//! - `actor::SessionManager` 持 `DashMap<session_id, Arc<SessionHandles>>`，每 session 一个
//!   tokio task 独占 `GameSession`，命令经 mpsc、事件经 broadcast。
//! - 路由层（`routes`）把 HTTP/WS 请求翻译成 `SessionCommand`，经 `SessionHandles` 投递。
//!
//! 工程铁律：
//! - 不静默吞错：缺凭据 → 401；未知 session / 错误凭据 → 403；非法 body → 400；engine 失败透传文案（见 `routes`）。
//! - 显式反馈：路由按 name 承诺，副作用（监听）显式发生在 main。

pub mod actor;
pub mod deployment;
pub mod identity;
pub mod identity_routes;
pub mod publisher;
mod restore_operations;
pub mod routes;
#[cfg(feature = "web-ui")]
mod web_ui;

pub use actor::{
    EngineUpdate, NewSessionError, PublicBaseline, RequestedSpeed, SendCommandError,
    SessionHandles, SessionManager, SpeedMetrics,
};
pub use publisher::{
    ClientFrameBuffer, FrameBufferError, PublisherFrame, MAX_BUFFERED_EVENTS_PER_CLIENT,
};
pub use routes::AppState;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, post};
use axum::Router;
use tower_http::cors::{Any, CorsLayer};
use tracing_subscriber::EnvFilter;

/// 存活探针：返回纯文本 "ok"。
async fn healthz() -> &'static str {
    "ok"
}

/// 构建应用路由（无副作用，可重复调用、可测试）。
///
/// 每次调用构造一个新的 `SessionManager`（生产用 `main` 调一次即可）。
/// 集成测试若需跨请求共享同一 session，请用 `app_router_with_manager`。
pub fn app_router() -> Router {
    app_router_with_state(AppState {
        manager: SessionManager::default(),
    })
}

/// 用给定 `SessionManager` 构建路由（跨请求共享 session 的测试场景）。
pub fn app_router_with_manager(manager: SessionManager) -> Router {
    app_router_with_state(AppState { manager })
}

/// 内部：由 `AppState` 装配完整路由树。
fn app_router_with_state(state: AppState) -> Router {
    let router = Router::new()
        .route(
            "/api/subscribe-rights-offering",
            post(routes::api_subscribe_rights_offering),
        )
        .route(
            "/api/propose-player-company-action",
            post(routes::api_propose_player_company_action),
        )
        .route(
            "/api/enqueue-report-correction",
            post(routes::api_enqueue_report_correction),
        )
        .route(
            "/api/cancel-report-correction",
            post(routes::api_cancel_report_correction),
        )
        .route("/healthz", get(healthz))
        .route("/api/setup-schema", get(routes::api_setup_schema))
        .route("/api/setup-resolve", post(routes::api_setup_resolve))
        .merge(routes::archive_router())
        .route("/api/new", post(routes::api_new))
        .route("/api/markets", get(routes::api_markets))
        .route("/api/market/context", get(routes::api_market_context))
        .route("/api/markets/join", post(routes::api_join_market))
        .route("/api/market/reset", post(routes::api_reset_market))
        .route(
            "/api/market/admission-cash",
            post(routes::api_admission_cash),
        )
        .route("/api/intent", post(routes::api_intent))
        .route(
            "/api/company-read-query",
            post(routes::api_company_read_query),
        )
        .route("/api/snapshot", get(routes::api_snapshot))
        .route(
            "/api/player-working-orders",
            get(routes::api_player_working_orders),
        )
        .route("/api/stock-history", get(routes::api_stock_history))
        .route(
            "/api/initial-allocation",
            get(routes::api_initial_allocation),
        )
        .route("/api/market-monitor", get(routes::api_market_monitor))
        .route("/api/host-capabilities", get(routes::api_host_capabilities))
        .route("/api/indicators", post(routes::api_calculate_indicators))
        .route("/api/host-query", post(routes::api_host_query))
        .route(
            "/api/companies/:company_id/reports",
            get(routes::api_public_report_page),
        )
        .route(
            "/api/companies/:company_id/reports/:report_id",
            get(routes::api_public_report),
        )
        .route(
            "/api/diagnostics/npc/:account",
            get(routes::api_npc_decision_diagnostics),
        )
        .route("/api/save", post(routes::api_save))
        .route(
            "/api/restore-operations/:id",
            get(routes::api_restore_operation),
        )
        .route("/api/load", post(routes::api_load))
        .route(
            "/api/speed",
            get(routes::api_speed_metrics).post(routes::api_speed),
        )
        .route("/api/running", post(routes::api_running))
        .route(
            "/api/pause-preferences",
            post(routes::api_pause_preferences),
        );
    #[cfg(feature = "host-parity")]
    let router = router
        .route(
            "/api/host-parity/advance-civil-day",
            post(routes::api_host_parity_advance_civil_day),
        )
        .route("/api/host-parity/step", post(routes::api_host_parity_step));
    #[cfg(all(feature = "host-parity", debug_assertions))]
    let router = router
        .route(
            "/api/host-parity/authority-contract/setup",
            get(routes::api_authority_contract_setup),
        )
        .route(
            "/api/host-parity/authority-contract/action",
            post(routes::api_authority_contract_action),
        )
        .route(
            "/api/host-parity/authority-contract/snapshot",
            post(routes::api_authority_contract_snapshot),
        );
    // B3 远程登录：身份路由（register/login/guest/logout/me）挂共享
    // SessionManager 的原生存储；独立 CORS 层（identity_router 自带
    // 8 KiB body 上限，不走 MAX_LOAD_BODY_BYTES 的存档大包口径）。
    let identities =
        identity_routes::identity_router(identity::IdentityService::new(state.manager.database()));
    router
        .route("/api/session", delete(routes::api_delete_session))
        .route("/ws", get(routes::ws_handler))
        // CORS（tower-http）：允许前端跨域访问（ADR-0005 §6，前端与后端不同 origin）。
        // 放在 with_state 之前，使其包裹全部路由（含 WS 握手前的 OPTIONS 预检）。
        .layer(cors_layer())
        .layer(DefaultBodyLimit::max(routes::MAX_LOAD_BODY_BYTES))
        .with_state(state)
        .merge(identities.layer(cors_layer()))
}

/// 构造 CORS 层。
///
/// 当前策略：`Any`（任意 origin / method / header）——契合本项目单机/局域网游戏的离线优先
/// 阶段（前端打包后可能经 file://、localhost、或局域网 IP 访问，origin 不固定）。
/// 联机鉴权落地后（ADR-0005 §5.4），应改为显式白名单 origin（见该 ADR）。
/// 此处不静默：若日后收紧策略，必须在对应 PR 里更新本注释与 ADR。
fn cors_layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any)
        .expose_headers([axum::http::HeaderName::from_static(
            "x-session-restore-outcome",
        )])
}

/// 初始化 tracing：默认 INFO 级别，允许用 `RUST_LOG` 覆盖。
///
/// 失败不静默：`try_init` 返回 Err 时说明已被初始化（重复 init 场景），
/// 此处用 `ok()` 抑制的是"已初始化"这一良性情况；真正的 panic 仍由 subscriber 捕获。
/// 注意：本函数预期在 main 早期调用一次。
pub fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        // 重复初始化时 try_init 返回 Err，属良性（如测试中多次构造），不静默吞业务错误。
        .try_init()
        .ok();
}
