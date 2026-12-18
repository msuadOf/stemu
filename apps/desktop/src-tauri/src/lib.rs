//! 桌面端 lib：Tauri 2 命令 + engine 直连（actor-per-session）。
//!
//! 设计与 `apps/server/src/actor.rs` 同源（ADR-0005 §5），针对单机桌面端裁剪：
//! - **无共享可变状态、无锁**：每个 `GameSession` 由独立 tokio task 独占 own；
//!   外部（Tauri command）一律经 **mpsc 命令通道** 与之交互。
//! - **事件出口**：actor 每 tick `step()` 产出 `Event[]`，经 `app.emit("engine-event", ...)`
//!   推给前端（区别于 server 的 broadcast —— 桌面端单窗口，事件直接 emit）。
//! - **步进节拍**：`interval = base_ms / speed`；`select!` 同时等命令与 interval tick。
//!
//! 当前单玩家模式：意图固定路由给玩家 `AccountId(0)`（与 web-wasm / server 一致）。
//!
//! 防御式（铁律二）：所有失败显式返回 `Result<_, String>`，绝不静默吞错。
//! Tauri command 的 `Err(String)` 会被前端 `invoke` 的 Promise reject 接住 → 显式展示。

pub use native_host::{
    actor, map_send_error, EngineEventPayload, GapNotice, HostEventSink, ObservedFailure,
    ObservedUpdate, ENGINE_EVENT_NAME, ENGINE_FAILURE_NAME,
};

use std::sync::Arc;

use actor::{SendCommandError, SessionManager};
#[cfg(feature = "host-parity")]
use engine::session::protocol::CivilUpdate;
use engine::session::protocol::{
    binary::{encode_tick_batch_envelope, TickBatchSkeleton},
    EngineUpdate,
};
use engine::{
    calendar::CivilDate,
    company::{PublicReportPage, PublicReportQuery, PublicReportSummary},
    AccountId, Intent, NpcDecisionDiagnostics, SaveSlot, SessionError, SessionSetup, Snapshot,
};
use serde::{Deserialize, Serialize};
use tauri::{
    ipc::{Channel, CommandArg, CommandItem, InvokeBody, InvokeError, InvokeResponseBody},
    AppHandle, Emitter, Manager, Runtime, State,
};

/// 可选的 Tauri 2 `Channel<InvokeResponseBody>` 命令参数包装：
/// `Channel` 仅实现 `CommandArg` 而非 `serde::Deserialize`，直接写 `Option<Channel>` 无法通过宏展开；
/// 通过显式 `CommandArg` 实现，允许前端传入 `onEvent: Channel` 启用 `SMG1 v1` 二进制通道，
/// 同时兼容未传入 `onEvent` 的既有测试与调用方。
struct OptionalEventChannel(Option<Channel<InvokeResponseBody>>);

impl<'de, R: Runtime> CommandArg<'de, R> for OptionalEventChannel {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        let missing_or_null = match command.message.payload() {
            InvokeBody::Json(serde_json::Value::Object(map)) => {
                matches!(map.get(command.key), None | Some(serde_json::Value::Null))
            }
            _ => false,
        };
        if missing_or_null {
            return Ok(Self(None));
        }
        Channel::<InvokeResponseBody>::from_command(command).map(|ch| Self(Some(ch)))
    }
}

#[derive(Serialize)]
struct TauriTickUpdateSkeleton<'a> {
    #[serde(rename = "TickBatch")]
    tick_batch: TickBatchSkeleton<'a>,
}

#[derive(Serialize)]
struct TauriObservedTickSkeleton<'a> {
    observer_lease: &'a str,
    session_id: &'a str,
    timeline_id: &'a str,
    update: TauriTickUpdateSkeleton<'a>,
    publication_ordinal: &'a str,
}

#[derive(Serialize)]
struct TauriRawTickSkeleton<'a> {
    session_id: &'a str,
    timeline_id: &'a str,
    update: TauriTickUpdateSkeleton<'a>,
}

/// 将 `ObservedUpdate::TickBatch` 打包为 ADR-0048 `SMG1 v1` 统一二进制信封；
/// 非 `TickBatch` 更新返回 `Ok(None)`，由调用方按 JSON 投递。
pub(crate) fn encode_tauri_observed_tick_batch(
    event: &ObservedUpdate,
) -> Result<Option<Vec<u8>>, String> {
    let EngineUpdate::TickBatch(batch) = &event.payload.update else {
        return Ok(None);
    };
    let skeleton = TauriObservedTickSkeleton {
        observer_lease: &event.observer_lease,
        session_id: &event.payload.session_id,
        timeline_id: &event.payload.timeline_id,
        update: TauriTickUpdateSkeleton {
            tick_batch: TickBatchSkeleton(batch),
        },
        publication_ordinal: &event.publication_ordinal,
    };
    let meta_json = serde_json::to_vec(&skeleton)
        .map_err(|error| format!("序列化 Tauri TickBatch 二进制信封元数据失败：{error}"))?;
    encode_tick_batch_envelope(&meta_json, batch)
        .map(Some)
        .map_err(|error| format!("编码 Tauri TickBatch SMG1 二进制帧失败：{error}"))
}

/// 将 `EngineEventPayload::TickBatch` 打包为 ADR-0048 `SMG1 v1` 统一二进制信封。
pub(crate) fn encode_tauri_raw_tick_batch(
    event: &EngineEventPayload,
) -> Result<Option<Vec<u8>>, String> {
    let EngineUpdate::TickBatch(batch) = &event.update else {
        return Ok(None);
    };
    let skeleton = TauriRawTickSkeleton {
        session_id: &event.session_id,
        timeline_id: &event.timeline_id,
        update: TauriTickUpdateSkeleton {
            tick_batch: TickBatchSkeleton(batch),
        },
    };
    let meta_json = serde_json::to_vec(&skeleton)
        .map_err(|error| format!("序列化 Tauri 原始 TickBatch 二进制信封元数据失败：{error}"))?;
    encode_tick_batch_envelope(&meta_json, batch)
        .map(Some)
        .map_err(|error| format!("编码 Tauri 原始 TickBatch SMG1 二进制帧失败：{error}"))
}

/// Tauri 桌面壳事件输出适配器：
/// - 若前端传入 `tauri::ipc::Channel<InvokeResponseBody>`，则在同一有序通道上以
///   `InvokeResponseBody::Raw` 投递 `SMG1 v1` 二进制 `TickBatch`，以 `InvokeResponseBody::Json`
///   投递日终与缺口通知，保证严格 FIFO 顺序且零 Base64 膨胀；
/// - 未传入通道时兼容既有 `AppHandle::emit("engine-event", ...)` JSON 路径。
pub struct TauriEventSink<R: Runtime> {
    app: AppHandle<R>,
    event_channel: Option<Channel<InvokeResponseBody>>,
}

impl<R: Runtime> Clone for TauriEventSink<R> {
    fn clone(&self) -> Self {
        Self {
            app: self.app.clone(),
            event_channel: self.event_channel.clone(),
        }
    }
}

impl<R: Runtime> TauriEventSink<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        Self {
            app,
            event_channel: None,
        }
    }

    pub fn with_channel(app: AppHandle<R>, channel: Channel<InvokeResponseBody>) -> Self {
        Self {
            app,
            event_channel: Some(channel),
        }
    }

    fn send_channel_json<T: Serialize>(
        channel: &Channel<InvokeResponseBody>,
        payload: &T,
        label: &str,
    ) -> Result<(), String> {
        let json = serde_json::to_string(payload)
            .map_err(|error| format!("序列化 Tauri Channel {label} 失败：{error}"))?;
        channel
            .send(InvokeResponseBody::Json(json))
            .map_err(|error| error.to_string())
    }
}

impl<R: Runtime> HostEventSink for TauriEventSink<R> {
    fn emit_observed_update(&self, event: ObservedUpdate) -> Result<(), String> {
        if let Some(channel) = &self.event_channel {
            if let Some(bytes) = encode_tauri_observed_tick_batch(&event)? {
                return channel
                    .send(InvokeResponseBody::Raw(bytes))
                    .map_err(|error| error.to_string());
            }
            return Self::send_channel_json(channel, &event, "observed_update");
        }
        self.app
            .emit(ENGINE_EVENT_NAME, event)
            .map_err(|error| error.to_string())
    }

    fn emit_raw_update(&self, event: EngineEventPayload) -> Result<(), String> {
        if let Some(channel) = &self.event_channel {
            if let Some(bytes) = encode_tauri_raw_tick_batch(&event)? {
                return channel
                    .send(InvokeResponseBody::Raw(bytes))
                    .map_err(|error| error.to_string());
            }
            return Self::send_channel_json(channel, &event, "raw_update");
        }
        self.app
            .emit(ENGINE_EVENT_NAME, event)
            .map_err(|error| error.to_string())
    }

    fn emit_failure(&self, event: ObservedFailure) -> Result<(), String> {
        self.app
            .emit(ENGINE_FAILURE_NAME, event)
            .map_err(|error| error.to_string())
    }

    fn emit_gap(&self, event: GapNotice) -> Result<(), String> {
        if let Some(channel) = &self.event_channel {
            return Self::send_channel_json(channel, &event, "gap_notice");
        }
        self.app
            .emit(ENGINE_EVENT_NAME, event)
            .map_err(|error| error.to_string())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCapabilities {
    pub npc_decision_diagnostics: bool,
    /// 新局可选功能声明：前端设置菜单据此禁用未支持的选项。
    pub new_game_features: engine::features::NewGameFeatureSupport,
}

#[tauri::command]
fn host_capabilities() -> HostCapabilities {
    HostCapabilities {
        npc_decision_diagnostics: cfg!(all(feature = "simulation-diagnostics", debug_assertions)),
        new_game_features: engine::features::new_game_feature_support(),
    }
}

#[tauri::command]
fn new_game_setup_schema() -> engine::setup_schema::SetupSchema {
    engine::setup_schema::new_game_setup_schema()
}

#[tauri::command]
fn resolve_new_game_setup(
    base_setup: SessionSetup,
    values: std::collections::BTreeMap<String, engine::setup_schema::SetupFieldValue>,
) -> Result<SessionSetup, engine::setup_schema::SetupValidationError> {
    engine::setup_schema::resolve_new_game_setup(base_setup, &values)
}

#[tauri::command]
fn calculate_indicators(
    prices: Vec<f64>,
    candles: Vec<engine::indicators::OhlcBar>,
) -> Result<engine::indicators::IndicatorResults, String> {
    engine::indicators::calculate_indicators(&prices, &candles, None)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn calculate_intraday_average(
    input: engine::IntradayAverageInput,
) -> Result<Option<engine::IntradayAverage>, String> {
    engine::calculate_intraday_average_from_input(&input).map_err(|error| error.to_string())
}

#[tauri::command]
fn calculate_intraday_average_curve(
    series_key: String,
    samples: Vec<engine::IntradayAverageInput>,
) -> Result<serde_json::Value, String> {
    if series_key.is_empty() {
        return Err("VWAP 曲线 series_key 不能为空".to_owned());
    }
    let results =
        engine::calculate_intraday_average_curve(&samples).map_err(|error| error.to_string())?;
    Ok(serde_json::json!({ "series_key": series_key, "results": results }))
}

// ── Tauri 命令 ──────────────────────────────────────────────────────────────

/// 创建会话：构造 `GameSession` → 建 mpsc → spawn actor task → 注册。
/// 返回 session_id（前端后续命令携带）。
///
/// 失败：engine 构造非法（`SessionError`）→ 显式 `Err(String)`，绝不静默（铁律二）。
#[tauri::command]
async fn create_session<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, DesktopState>,
    setup: SessionSetup,
    seed: String,
    on_event: OptionalEventChannel,
) -> Result<String, String> {
    let seed = seed
        .parse::<u64>()
        .map_err(|error| format!("随机种子必须是 0..=u64::MAX 的十进制整数：{error}"))?;
    let manager = state.manager.clone();
    let sink = match on_event.0 {
        Some(channel) => TauriEventSink::with_channel(app, channel),
        None => TauriEventSink::new(app),
    };
    let session_id = manager
        .new_session(setup, seed, sink)
        .await
        .map_err(|error| match error {
            actor::DesktopSessionInitError::Session(source) => map_session_error(source),
            actor::DesktopSessionInitError::Archive(source) => source.to_string(),
        })?;
    Ok(session_id)
}

/// 入队玩家意图（固定玩家 `AccountId(0)`）。
#[tauri::command]
async fn enqueue(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    intent: Intent,
) -> Result<(), String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .enqueue(parse_generation(generation)?, intent)
        .await
        .map_err(map_send_error)
}

/// 取完整快照（首次连 / 重连 / 存档）。
#[tauri::command]
async fn snapshot(state: State<'_, DesktopState>, session_id: String) -> Result<Snapshot, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles.snapshot().await.map_err(map_send_error)
}

#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
enum BaselineIpcError {
    Committed {
        failure: actor::HostFailure,
        replacement: engine::session::replacement::CommitReceipt,
        timeline_id: String,
    },
    Catalog(actor::HostFailure),
    Existing(String),
}

impl From<String> for BaselineIpcError {
    fn from(error: String) -> Self {
        Self::Existing(error)
    }
}

fn map_baseline_error(
    error: actor::BaselineRequestError,
    operation: &'static str,
    location: &'static str,
) -> BaselineIpcError {
    match error {
        actor::BaselineRequestError::Baseline(actor::BaselineError::Committed {
            failure,
            replacement,
            timeline_id,
        }) => BaselineIpcError::Committed {
            failure: *failure,
            replacement,
            timeline_id,
        },
        actor::BaselineRequestError::Baseline(actor::BaselineError::Catalog(error)) => {
            BaselineIpcError::Catalog(actor::HostFailure::catalog(&error, operation, location))
        }
        actor::BaselineRequestError::Baseline(actor::BaselineError::Session(error)) => {
            BaselineIpcError::Existing(map_send_error(SendCommandError::Rejected(
                error.to_string(),
            )))
        }
        actor::BaselineRequestError::Baseline(actor::BaselineError::Archive(error)) => {
            BaselineIpcError::Existing(error.to_string())
        }
        actor::BaselineRequestError::Command(error) => {
            BaselineIpcError::Existing(map_send_error(error))
        }
    }
}

#[tauri::command]
async fn engine_baseline(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
) -> Result<actor::RestoreResult, BaselineIpcError> {
    let handles = lookup_handles(&state, &session_id)
        .await
        .map_err(map_send_error)?;
    handles
        .query_baseline(parse_generation(generation)?)
        .await
        .map_err(|error| {
            map_baseline_error(error, "query_baseline", "desktop.actor.query_baseline")
        })
}

#[tauri::command]
async fn engine_ack_observer(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    observer_lease: String,
    ordinal: String,
) -> Result<(), String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .acknowledge_observer(
            parse_generation(generation)?,
            parse_generation(observer_lease)?,
            parse_generation(ordinal)?,
        )
        .await
}

#[tauri::command]
async fn engine_hold_observer(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    observer_lease: String,
    held: bool,
) -> Result<(), String> {
    lookup_handles(&state, &session_id)
        .await?
        .set_observer_held(
            parse_generation(generation)?,
            parse_generation(observer_lease)?,
            held,
        )
        .await
}

#[tauri::command]
async fn engine_resume_observer(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    observer_lease: String,
    ordinal: String,
) -> Result<(), String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .resume_observer(
            parse_generation(generation)?,
            parse_generation(observer_lease)?,
            parse_generation(ordinal)?,
        )
        .await
}

#[tauri::command]
async fn player_working_orders(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
) -> Result<actor::GenerationResponse<serde_json::Value>, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .player_working_orders(parse_generation(generation)?)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn host_history_query(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    query: actor::HistoryQuery,
) -> Result<actor::GenerationResponse<serde_json::Value>, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .host_history_query(parse_generation(generation)?, query)
        .await
}

#[tauri::command]
async fn query_stock_history(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    code: engine::StockId,
) -> Result<actor::GenerationResponse<engine::session::HistoricalStockData>, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .query_stock_history(parse_generation(generation)?, code)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn initial_allocation(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
) -> Result<actor::GenerationResponse<engine::session::InitialAllocation>, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .initial_allocation(parse_generation(generation)?)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn market_monitor(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
) -> Result<actor::GenerationResponse<engine::session::MarketMonitorSnapshot>, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .market_monitor(parse_generation(generation)?)
        .await
        .map_err(map_send_error)
}

/// 取不含历史日 K 的轻量运行快照（跨日 UI 同步）。
#[tauri::command]
async fn runtime_snapshot(
    state: State<'_, DesktopState>,
    session_id: String,
) -> Result<Snapshot, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles.runtime_snapshot().await.map_err(map_send_error)
}

#[tauri::command]
async fn civil_date(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
) -> Result<actor::GenerationResponse<CivilDate>, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .civil_date(parse_generation(generation)?)
        .await
        .map_err(map_send_error)
}

#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", content = "data")]
enum CompanyReadIpcError {
    Session { message: String },
    Query(engine::session::protocol::CompanyReadFailure),
}

#[tauri::command]
async fn company_read_query(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    query: engine::session::protocol::CompanyReadQuery,
) -> Result<actor::CompanyReadResponse, CompanyReadIpcError> {
    let handles = lookup_handles(&state, &session_id).await.map_err(|error| {
        CompanyReadIpcError::Session {
            message: error.to_string(),
        }
    })?;
    let generation =
        parse_generation(generation).map_err(|message| CompanyReadIpcError::Session { message })?;
    handles
        .company_read_query(generation, query)
        .await
        .map_err(|error| match error {
            actor::CompanyReadHostError::Session { message } => {
                CompanyReadIpcError::Session { message }
            }
            actor::CompanyReadHostError::Query(error) => {
                eprintln!("desktop.company_read_query 领域拒绝：{error:?}");
                CompanyReadIpcError::Query(error.public_failure())
            }
        })
}

#[tauri::command]
async fn subscribe_rights_offering(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    event_id: String,
    requested_shares: String,
) -> Result<actor::RightsSubscriptionResponse, actor::CompanyWriteHostFailure> {
    let requested_shares = parse_subscription_shares(&requested_shares)
        .map_err(|message| actor::CompanyWriteHostFailure::Session { message })?;
    let handles = lookup_handles(&state, &session_id).await.map_err(|error| {
        actor::CompanyWriteHostFailure::Session {
            message: error.to_string(),
        }
    })?;
    let generation = parse_generation(generation)
        .map_err(|message| actor::CompanyWriteHostFailure::Session { message })?;
    handles
        .subscribe_rights_offering(generation, event_id, requested_shares)
        .await
        .map_err(|error| {
            eprintln!("desktop.subscribe_rights_offering 领域拒绝：{error:?}");
            error.public_failure()
        })
}

#[tauri::command]
async fn propose_player_company_action(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    proposal: engine::session::PlayerCompanyProposal,
) -> Result<actor::CompanyProposalResponse, actor::CompanyWriteHostFailure> {
    let handles = lookup_handles(&state, &session_id).await.map_err(|error| {
        actor::CompanyWriteHostFailure::Session {
            message: error.to_string(),
        }
    })?;
    let generation = parse_generation(generation)
        .map_err(|message| actor::CompanyWriteHostFailure::Session { message })?;
    handles
        .propose_player_company_action(generation, proposal)
        .await
        .map_err(|error| {
            eprintln!("desktop.propose_player_company_action 领域拒绝：{error:?}");
            error.public_failure()
        })
}

#[tauri::command]
async fn enqueue_report_correction(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    request: engine::session::CompanyReportCorrection,
) -> Result<actor::ReportCorrectionResponse, actor::CompanyWriteHostFailure> {
    let handles = lookup_handles(&state, &session_id).await.map_err(|error| {
        actor::CompanyWriteHostFailure::Session {
            message: error.to_string(),
        }
    })?;
    let generation = parse_generation(generation)
        .map_err(|message| actor::CompanyWriteHostFailure::Session { message })?;
    handles
        .enqueue_report_correction(generation, request)
        .await
        .map_err(|error| {
            eprintln!("desktop.enqueue_report_correction 领域拒绝：{error:?}");
            error.public_failure()
        })
}

#[tauri::command]
async fn cancel_report_correction(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    operation_id: String,
) -> Result<actor::ReportCorrectionResponse, actor::CompanyWriteHostFailure> {
    let handles = lookup_handles(&state, &session_id).await.map_err(|error| {
        actor::CompanyWriteHostFailure::Session {
            message: error.to_string(),
        }
    })?;
    let generation = parse_generation(generation)
        .map_err(|message| actor::CompanyWriteHostFailure::Session { message })?;
    handles
        .cancel_report_correction(generation, operation_id)
        .await
        .map_err(|error| {
            eprintln!("desktop.cancel_report_correction 领域拒绝：{error:?}");
            error.public_failure()
        })
}

#[tauri::command]
async fn public_reports(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    query: PublicReportQuery,
) -> Result<actor::GenerationResponse<PublicReportPage>, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .public_reports(parse_generation(generation)?, query)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn public_report_by_id(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    id: String,
) -> Result<actor::GenerationResponse<PublicReportSummary>, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .public_report_by_id(parse_generation(generation)?, id)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn npc_decision_diagnostics(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    account: u64,
) -> Result<actor::GenerationResponse<NpcDecisionDiagnostics>, String> {
    if !cfg!(all(feature = "simulation-diagnostics", debug_assertions)) {
        return Err("NPC 决策诊断仅在启用开发诊断的非 release 桌面端可用".into());
    }
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .npc_decision_diagnostics(parse_generation(generation)?, AccountId(account))
        .await
        .map_err(map_send_error)
}

/// 读取桌面 actor 权威的设定速度与最近实际 tick/现实秒采样。
#[tauri::command]
async fn speed_metrics(
    state: State<'_, DesktopState>,
    session_id: String,
) -> Result<actor::SpeedMetrics, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles.speed_metrics().await.map_err(map_send_error)
}

/// 在 actor 内串行生成存档，避免与正在执行的 step 形成撕裂状态。
#[tauri::command]
async fn save_session(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    candidate: Option<engine::session::protocol::SaveCandidateKey>,
) -> Result<SaveSlot, String> {
    let handles = lookup_handles(&state, &session_id).await?;
    handles
        .save(parse_generation(generation)?, candidate)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn has_desktop_archive(state: State<'_, DesktopState>) -> Result<bool, String> {
    state
        .manager
        .has_startup_archive()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn delete_desktop_archive(state: State<'_, DesktopState>) -> Result<(), String> {
    state
        .manager
        .delete_startup_archive()
        .await
        .map_err(|error| error.to_string())
}

/// 无会话时读取已落盘的快速槽；运行中在该会话的归档 FIFO 后读取。
#[tauri::command]
async fn load_desktop_archive(
    state: State<'_, DesktopState>,
    session_id: Option<String>,
) -> Result<Option<SaveSlot>, String> {
    match session_id {
        Some(session_id) => lookup_handles(&state, &session_id)
            .await?
            .read_quick_archive()
            .await
            .map_err(map_send_error),
        None => state
            .manager
            .read_startup_archive()
            .await
            .map_err(|error| error.to_string()),
    }
}

/// 原子恢复存档；校验失败时 actor 保留原会话，前端可继续运行或修正文件。
#[tauri::command]
async fn restore_session(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    slot: SaveSlot,
) -> Result<actor::RestoreResult, BaselineIpcError> {
    let handles = lookup_handles(&state, &session_id)
        .await
        .map_err(map_send_error)?;
    handles
        .restore(parse_generation(generation)?, slot)
        .await
        .map_err(|error| map_baseline_error(error, "restore", "desktop.actor.restore"))
}

#[cfg(feature = "host-parity")]
#[tauri::command]
fn authority_contract_setup() -> serde_json::Value {
    actor::authority_contract_capabilities()
}
#[cfg(feature = "host-parity")]
#[tauri::command]
async fn authority_contract_step(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    id: String,
    checkpoint: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    lookup_handles(&state, &session_id)
        .await?
        .authority_contract_step(parse_generation(generation)?, id, checkpoint)
        .await
}
#[cfg(feature = "host-parity")]
#[tauri::command]
async fn authority_contract_snapshot(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
    id: String,
) -> Result<serde_json::Value, String> {
    lookup_handles(&state, &session_id)
        .await?
        .authority_contract_snapshot(parse_generation(generation)?, id)
        .await
}

#[cfg(feature = "host-parity")]
#[tauri::command]
async fn host_parity_advance_civil_day(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
) -> Result<CivilUpdate, String> {
    lookup_handles(&state, &session_id)
        .await?
        .advance_civil_day(parse_generation(generation)?)
        .await
        .map_err(map_send_error)
}

#[cfg(feature = "host-parity")]
#[tauri::command]
async fn host_parity_step(
    state: State<'_, DesktopState>,
    session_id: String,
    generation: String,
) -> Result<engine::session::protocol::EngineUpdate, String> {
    lookup_handles(&state, &session_id)
        .await?
        .step(parse_generation(generation)?)
        .await
        .map_err(map_send_error)
}

/// 改变步进倍速（仅调整 interval，不立即 step），等待 actor 应用确认。
#[derive(Debug, Deserialize)]
enum SpeedRequest {
    Fixed(f64),
    Fastest,
}

#[tauri::command]
async fn set_speed(
    state: State<'_, DesktopState>,
    session_id: String,
    speed: SpeedRequest,
) -> Result<(), String> {
    let handles = lookup_handles(&state, &session_id).await?;
    let multiplier = match speed {
        SpeedRequest::Fixed(value) if value.is_finite() && value > 0.0 => value,
        SpeedRequest::Fixed(value) => {
            return Err(format!("非法速度倍率：{value}（必须为有限正数）"));
        }
        SpeedRequest::Fastest => f64::INFINITY,
    };
    handles.set_speed(multiplier).await.map_err(map_send_error)
}

#[tauri::command]
async fn pause_session(state: State<'_, DesktopState>, session_id: String) -> Result<(), String> {
    lookup_handles(&state, &session_id)
        .await?
        .set_running(false)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn set_pause_preferences(
    state: State<'_, DesktopState>,
    session_id: String,
    preferences: engine::session::protocol::PausePreferences,
) -> Result<(), String> {
    lookup_handles(&state, &session_id)
        .await?
        .set_pause_preferences(preferences)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn resume_session(state: State<'_, DesktopState>, session_id: String) -> Result<(), String> {
    lookup_handles(&state, &session_id)
        .await?
        .set_running(true)
        .await
        .map_err(map_send_error)
}

#[tauri::command]
async fn stop_session(state: State<'_, DesktopState>, session_id: String) -> Result<(), String> {
    let handles = state
        .manager
        .remove(&session_id)
        .await
        .ok_or_else(|| map_send_error(SendCommandError::ActorGone))?;
    handles.shutdown().await.map_err(map_send_error)
}

// ── 桥接 helper ─────────────────────────────────────────────────────────────

/// 取 session 句柄；不存在 → 显式 `ActorGone`（不静默返回空）。
async fn lookup_handles(
    state: &State<'_, DesktopState>,
    session_id: &str,
) -> Result<Arc<actor::SessionHandles>, SendCommandError> {
    state
        .manager
        .lookup(session_id)
        .await
        .ok_or(SendCommandError::ActorGone)
}

fn parse_subscription_shares(value: &str) -> Result<u64, String> {
    if value.is_empty()
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err("认购股数必须是规范的 0..=u64::MAX 十进制字符串".into());
    }
    value
        .parse()
        .map_err(|_| "认购股数必须是规范的 0..=u64::MAX 十进制字符串".into())
}

fn parse_generation(generation: String) -> Result<u64, String> {
    if generation.is_empty()
        || !generation.bytes().all(|byte| byte.is_ascii_digit())
        || (generation.len() > 1 && generation.starts_with('0'))
    {
        return Err("会话世代必须是规范的 0..=u64::MAX 十进制整数".to_owned());
    }
    generation
        .parse::<u64>()
        .map_err(|error| format!("会话世代必须是 0..=u64::MAX 的十进制整数：{error}"))
}

/// `SessionError` → 前端可读字符串（保留原 message，便于复现）。
fn map_session_error(e: SessionError) -> String {
    format!("创建会话失败：{e}")
}

/// `SendCommandError` → 前端可读字符串。
/// 进程级共享状态：会话注册表（Tauri `.manage` 注入）。
#[derive(Default)]
pub struct DesktopState {
    pub(crate) manager: SessionManager,
}

#[cfg(not(feature = "host-parity"))]
fn command_builder<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .manage(DesktopState::default())
        .invoke_handler(tauri::generate_handler![
            create_session,
            enqueue,
            snapshot,
            engine_baseline,
            engine_hold_observer,
            engine_resume_observer,
            engine_ack_observer,
            host_capabilities,
            new_game_setup_schema,
            resolve_new_game_setup,
            calculate_indicators,
            calculate_intraday_average,
            calculate_intraday_average_curve,
            player_working_orders,
            query_stock_history,
            host_history_query,
            initial_allocation,
            market_monitor,
            runtime_snapshot,
            civil_date,
            public_reports,
            company_read_query,
            subscribe_rights_offering,
            propose_player_company_action,
            enqueue_report_correction,
            cancel_report_correction,
            public_report_by_id,
            npc_decision_diagnostics,
            speed_metrics,
            save_session,
            has_desktop_archive,
            delete_desktop_archive,
            load_desktop_archive,
            restore_session,
            set_speed,
            pause_session,
            set_pause_preferences,
            resume_session,
            stop_session,
        ])
}

#[cfg(feature = "host-parity")]
fn command_builder<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .manage(DesktopState::default())
        .invoke_handler(tauri::generate_handler![
            create_session,
            enqueue,
            snapshot,
            engine_baseline,
            engine_hold_observer,
            engine_resume_observer,
            engine_ack_observer,
            host_capabilities,
            new_game_setup_schema,
            resolve_new_game_setup,
            calculate_indicators,
            calculate_intraday_average,
            calculate_intraday_average_curve,
            player_working_orders,
            query_stock_history,
            host_history_query,
            initial_allocation,
            market_monitor,
            runtime_snapshot,
            civil_date,
            public_reports,
            company_read_query,
            subscribe_rights_offering,
            propose_player_company_action,
            enqueue_report_correction,
            cancel_report_correction,
            public_report_by_id,
            npc_decision_diagnostics,
            speed_metrics,
            save_session,
            has_desktop_archive,
            delete_desktop_archive,
            load_desktop_archive,
            restore_session,
            authority_contract_setup,
            authority_contract_step,
            authority_contract_snapshot,
            host_parity_advance_civil_day,
            host_parity_step,
            set_speed,
            pause_session,
            set_pause_preferences,
            resume_session,
            stop_session,
        ])
}

/// Tauri 应用入口（main.rs 调用一次）。
///
/// 注册命令 + 注入状态。失败时 panic（防御式：Tauri 启动失败属不可恢复，应显式崩溃而非静默）。
pub fn run() {
    run_app(tauri::Builder::default(), None);
}

/// 仅测试程序传入带内嵌 WebDriver 的 Builder，使用独立存档。
#[cfg(feature = "ui-smoke")]
pub fn run_ui_smoke(builder: tauri::Builder<tauri::Wry>, archive: std::path::PathBuf) {
    run_app(builder, Some(archive));
}

fn run_app(builder: tauri::Builder<tauri::Wry>, archive: Option<std::path::PathBuf>) {
    let mut context = tauri::generate_context!();
    if archive.is_some() {
        context.config_mut().identifier.push_str(".smoke");
    }
    command_builder(builder)
        .setup(move |app| {
            engine::runtime::validate_production_step_runtime(
                std::env::var_os("ENGINE_STEP_RUNTIME").as_deref(),
            )?;
            let path = match archive {
                Some(path) => path,
                None => app.path().app_data_dir()?.join("archive.sqlite3"),
            };
            let database = native_store::NativeDatabase::open(&path)?;
            app.state::<DesktopState>()
                .manager
                .initialize_archive(database)?;
            Ok(())
        })
        .run(context)
        .expect("启动 Tauri 应用失败（见上方错误）—— 不可恢复，显式崩溃。");
}

#[cfg(test)]
mod lib_tests;

#[cfg(test)]
mod company_write_tests;
