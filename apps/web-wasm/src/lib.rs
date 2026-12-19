//! engine → WASM 绑定（ADR-0007 §4）。
//!
//! Native 与 WASM 产品均使用同一 World；WASM 宿主显式初始化 wait settings 和线程门面，未就绪
//! 时创建或恢复会话须报错，不切换到旧管线。WASM 多 worker 产物由 wasm32 nightly build 配置
//!（`+atomics`、`build-std`）构建，宿主以 COOP/COEP 与共享内存门禁提供运行环境；完整验收
//! 以对应验收记录为准。
//!
//! GameSession 不可序列化（含 `Box<dyn Strategy + Send + Sync>`），故存于 thread_local
//! 句柄注册表；仅 `Snapshot`/`Event`/`Intent`/`SessionSetup` 经 serde-wasm-bindgen 跨界。
//! JS 持 u32 句柄调 create/step/snapshot/enqueue/drop。
//!
//! 纯前端单机：player 固定 AccountId(0)（enqueue 不带 player_id）。

use engine::company::{PublicReportPage, PublicReportQuery, PublicReportSummary};
use engine::session::protocol::{EngineUpdate, ProtocolSession, SaveCandidateKey};
use engine::session::{
    CurrentMinuteHistoryRequest, HostRuntimeTopology, MarketHistoryRequest,
    PersonalTradeHistoryRequest,
};
use engine::{AccountId, Intent, SaveSlot, SessionError, SessionSetup};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{hash_map::Entry, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use wasm_bindgen::prelude::*;

mod js_serde;

/// 纯 ABI 判别；没有可以切换交易管线的宿主 setter。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn world_runtime_abi_version() -> u32 {
    1
}

/// 序列化为 JsValue。所有 map 统一输出 null-prototype 普通对象。
fn to_js<T: Serialize>(v: &T) -> Result<JsValue, JsValue> {
    js_serde::to_js(v)
}

fn public_dto_to_js<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    js_serde::to_js(value)
}

#[derive(Debug, Serialize)]
struct CompanyReadResponse {
    owner: AccountId,
    value: engine::session::protocol::CompanyReadResult,
}

fn query_company_reads(
    session: &ProtocolSession,
    query: engine::session::protocol::CompanyReadQuery,
) -> Result<CompanyReadResponse, engine::session::protocol::CompanyReadError> {
    let owner = AccountId(0);
    session
        .company_read_query(owner, query)
        .map(|value| CompanyReadResponse { owner, value })
}

/// 只读公司事实；句柄来自实际 registry，账户不由 JS 请求指定。
#[wasm_bindgen]
pub fn company_read_query(handle: u32, query: JsValue) -> Result<JsValue, JsValue> {
    let query = serde_wasm_bindgen::from_value(query)?;
    with_session(handle, |session| {
        match query_company_reads(session, query) {
            Ok(response) => public_dto_to_js(&response),
            Err(error) => Err(public_dto_to_js(&error.public_failure())?),
        }
    })
}

fn propose_company_action(
    session: &mut ProtocolSession,
    proposal: engine::session::PlayerCompanyProposal,
) -> Result<
    engine::session::PlayerCompanyCommandReceipt,
    engine::session::protocol::CompanyWriteError,
> {
    session
        .propose_player_company_action(AccountId(0), proposal)
        .map_err(Into::into)
}

fn enqueue_correction(
    session: &mut ProtocolSession,
    request: engine::session::CompanyReportCorrection,
) -> Result<
    engine::session::protocol::ReportCorrectionAcknowledgement,
    engine::session::protocol::CompanyWriteError,
> {
    let epoch = session.game().report_correction_epoch();
    let operation_id = request.operation_id.clone();
    session.enqueue_report_correction(&epoch, request)?;
    Ok(engine::session::protocol::ReportCorrectionAcknowledgement { operation_id })
}

fn cancel_correction(
    session: &mut ProtocolSession,
    operation_id: &str,
) -> Result<
    engine::session::protocol::ReportCorrectionAcknowledgement,
    engine::session::protocol::CompanyWriteError,
> {
    let epoch = session.game().report_correction_epoch();
    session.cancel_report_correction(&epoch, operation_id)?;
    Ok(engine::session::protocol::ReportCorrectionAcknowledgement {
        operation_id: operation_id.to_owned(),
    })
}

fn parse_rights_shares(value: &str) -> Result<u64, &'static str> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err("配股认购股数必须是规范的 u64 十进制字符串");
    }
    value.parse().map_err(|_| "配股认购股数超出 u64 范围")
}

fn subscribe_rights(
    session: &mut ProtocolSession,
    event_id: &str,
    shares: u64,
) -> Result<engine::session::RightsSubscriptionReceipt, engine::session::protocol::CompanyWriteError>
{
    session.subscribe_rights_offering(AccountId(0), event_id, shares)
}

#[wasm_bindgen]
pub fn subscribe_rights_offering(
    handle: u32,
    event_id: String,
    requested_shares: String,
) -> Result<JsValue, JsValue> {
    market_runner::require_write(handle)?;
    let shares = parse_rights_shares(&requested_shares).map_err(JsValue::from_str)?;
    with_session(handle, |session| {
        match subscribe_rights(session, &event_id, shares) {
            Ok(receipt) => public_dto_to_js(&receipt),
            Err(error) => company_write_error_to_js(handle, error, session),
        }
    })
}

fn company_write_error_to_js(
    handle: u32,
    error: engine::session::protocol::CompanyWriteError,
    session: &ProtocolSession,
) -> Result<JsValue, JsValue> {
    // JavaScript 只接收公开投影；可信 console 保留本地 Session 的原 typed cause。
    log_company_write_error(&error);
    if let Some(fatal) = session
        .require_healthy()
        .err()
        .or_else(|| error.step_fatal().cloned())
    {
        let failure = HostFailure::step(fatal).at_session(session);
        let message = failure.message.clone();
        if market_runner::report_operation_failure(handle, session, failure.clone())? {
            // 控制端只结束请求；结构化首错已由发布者排在成功前缀之后。
            return Err(JsValue::from_str(&message));
        }
        return Err(step_update_error_to_js(StepUpdateError::Fatal(Box::new(
            failure,
        ))));
    }
    Err(public_dto_to_js(&error.public_failure())?)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn log_company_write_error_message(message: &str);
}

fn log_company_write_error(error: &engine::session::protocol::CompanyWriteError) {
    #[cfg(target_arch = "wasm32")]
    log_company_write_error_message(&format!("web-wasm 公司写命令拒绝：{error:?}"));
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("web-wasm 公司写命令拒绝：{error:?}");
}

#[wasm_bindgen]
pub fn propose_player_company_action(handle: u32, proposal: JsValue) -> Result<JsValue, JsValue> {
    market_runner::require_write(handle)?;
    let proposal = serde_wasm_bindgen::from_value(proposal)?;
    with_session(handle, |session| {
        match propose_company_action(session, proposal) {
            Ok(receipt) => public_dto_to_js(&serde_json::json!({ "receipt": receipt })),
            Err(error) => company_write_error_to_js(handle, error, session),
        }
    })
}

#[wasm_bindgen]
pub fn enqueue_report_correction(handle: u32, request: JsValue) -> Result<JsValue, JsValue> {
    market_runner::require_write(handle)?;
    let request = serde_wasm_bindgen::from_value(request)?;
    with_session(handle, |session| {
        match enqueue_correction(session, request) {
            Ok(acknowledgement) => public_dto_to_js(&acknowledgement),
            Err(error) => company_write_error_to_js(handle, error, session),
        }
    })
}

#[wasm_bindgen]
pub fn cancel_report_correction(handle: u32, operation_id: String) -> Result<JsValue, JsValue> {
    market_runner::require_write(handle)?;
    with_session(handle, |session| {
        match cancel_correction(session, &operation_id) {
            Ok(acknowledgement) => public_dto_to_js(&acknowledgement),
            Err(error) => company_write_error_to_js(handle, error, session),
        }
    })
}

#[cfg(test)]
mod company_write_tests;

fn save_to_js<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    to_js(value)
}

thread_local! {
    static REGISTRY: RefCell<SessionRegistry> = RefCell::new(SessionRegistry::default());
}

#[cfg(test)]
mod protocol_tests;
static NEXT: AtomicU32 = AtomicU32::new(1);
static INGRESS: Mutex<Option<HashMap<u32, engine::SharedSessionIngress>>> = Mutex::new(None);

#[derive(Debug)]
struct WasmRuntimeRequired(String);

impl std::fmt::Display for WasmRuntimeRequired {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "WASM_RUNTIME_NOT_READY：{}", self.0)
    }
}

#[cfg(any(target_family = "wasm", test))]
fn require_wasm_substrate(
    check: impl FnOnce() -> Result<(), String>,
) -> Result<(), WasmRuntimeRequired> {
    check().map_err(WasmRuntimeRequired)
}

#[cfg(any(target_family = "wasm", test))]
fn require_wasm_wait_ready() -> Result<(), WasmRuntimeRequired> {
    #[cfg(target_family = "wasm")]
    {
        require_wasm_substrate(|| libos::wait::wasm_wait_abort_layout().map(|_| ()))
    }
    #[cfg(all(test, not(target_family = "wasm")))]
    {
        require_wasm_substrate(|| Ok(()))
    }
}

fn require_wasm_runtime() -> Result<(), WasmRuntimeRequired> {
    #[cfg(target_family = "wasm")]
    {
        require_wasm_wait_ready()?;
        require_wasm_substrate(|| {
            libos::thread_facade::facade_layout()
                .map(|_| ())
                .map_err(|error| error.to_string())
        })
    }
    #[cfg(not(target_family = "wasm"))]
    {
        // Native 宿主测试直接运行同一 World，不需要 WASM 内存和 slot。
        Ok(())
    }
}

#[derive(Debug)]
enum HostSessionInitError {
    WasmRuntimeRequired(WasmRuntimeRequired),
    Session(SessionError),
}

impl std::fmt::Display for HostSessionInitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WasmRuntimeRequired(error) => std::fmt::Display::fmt(error, formatter),
            Self::Session(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl From<SessionError> for HostSessionInitError {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

fn host_session_init_error_to_js(error: HostSessionInitError) -> JsValue {
    match error {
        HostSessionInitError::WasmRuntimeRequired(error) => JsValue::from_str(&error.to_string()),
        HostSessionInitError::Session(error) => session_error_to_js(error),
    }
}

fn ingress_operation<T>(
    operation: impl FnOnce(&mut HashMap<u32, engine::SharedSessionIngress>) -> Result<T, SessionError>,
) -> Result<T, SessionError> {
    let mut registry = INGRESS.lock().map_err(|_| {
        // 1300：WASM ingress registry 锁中毒。
        SessionError::ResourceLimit(engine::error::ValidationFault::bare(1300))
    })?;
    operation(registry.get_or_insert_with(HashMap::new))
}

fn reserve_session_handle(next: &AtomicU32) -> Result<u32, SessionError> {
    next.fetch_update(
        Ordering::SeqCst,
        Ordering::SeqCst,
        |candidate| match candidate {
            0 => None,
            u32::MAX => Some(0),
            _ => Some(candidate + 1),
        },
    )
    .map_err(|_| {
        // 1301：WASM 会话句柄耗尽。
        SessionError::ResourceLimit(engine::error::ValidationFault::bare(1301))
    })
}

/// WASM Worker 局部的句柄 owner；ProtocolSession 仍拥有引擎状态。
#[derive(Default)]
struct SessionRegistry {
    sessions: HashMap<u32, ProtocolSession>,
    generations: HashMap<u32, u64>,
    prepared_replacements: HashMap<u32, engine::session::replacement::ReplacementPlan>,
    runtime_topology: HostRuntimeTopology,
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
mod libos_join_verification;
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
mod libos_performance_verification;
mod market_runner;
mod shutdown;

impl SessionRegistry {
    fn register(
        &mut self,
        session: ProtocolSession,
        next: &AtomicU32,
    ) -> Result<u32, SessionError> {
        let id = reserve_session_handle(next)?;
        match self.sessions.entry(id) {
            Entry::Vacant(entry) => {
                ingress_operation(|registry| {
                    if registry.contains_key(&id) {
                        // 1302：ingress token 重复登记；ctx[0]=token。
                        return Err(SessionError::ResourceLimit(
                            engine::error::ValidationFault::new(1302, vec![u64::from(id)]),
                        ));
                    }
                    registry.insert(id, session.shared_ingress());
                    Ok(())
                })?;
                entry.insert(session);
                self.generations.insert(id, 1);
                Ok(id)
            }
            Entry::Occupied(_) => Err(SessionError::Step(
                engine::session::StepFatal::InvariantViolation {
                    location: "SessionRegistry::register".into(),
                    description: format!("WASM 会话句柄 {id} 已登记，禁止覆盖现有会话"),
                },
            )),
        }
    }

    fn create(&mut self, setup: SessionSetup, seed: u64) -> Result<u32, HostSessionInitError> {
        require_wasm_runtime().map_err(HostSessionInitError::WasmRuntimeRequired)?;
        let session = ProtocolSession::new_with_topology(setup, seed, self.runtime_topology)?;
        self.register(session, &NEXT).map_err(Into::into)
    }

    fn restore(&mut self, slot: &SaveSlot) -> Result<u32, HostSessionInitError> {
        require_wasm_runtime().map_err(HostSessionInitError::WasmRuntimeRequired)?;
        let session = ProtocolSession::restore_with_topology(slot, self.runtime_topology)?;
        self.register(session, &NEXT).map_err(Into::into)
    }

    fn with_session<T>(
        &mut self,
        handle: u32,
        operation: impl FnOnce(&mut ProtocolSession) -> T,
    ) -> Result<T, String> {
        self.sessions
            .get_mut(&handle)
            .map(operation)
            .ok_or_else(|| format!("invalid session handle: {handle}"))
    }

    /// prepare 成功后才能进入单向退役：关闭共享 producer 并撤销查找 token，尚未换代。
    fn fence_replacement(
        &mut self,
        previous: u32,
        candidate: u32,
        generation: u64,
    ) -> Result<(), SessionError> {
        let reject = || SessionError::InvalidSave(engine::ValidationFault::bare(1290));
        if previous == candidate
            || self.generations.get(&previous) != Some(&generation)
            || !self.sessions.contains_key(&candidate)
        {
            return Err(reject());
        }
        self.prepared_replacements
            .get(&candidate)
            .ok_or_else(reject)?
            .require_current(generation)?;
        let old = self
            .sessions
            .get(&previous)
            .ok_or_else(reject)?
            .shared_ingress();
        // close 与 enqueue 共用锁；返回后已获取 capability 的独立 intake 也不能再接纳命令。
        self.prepared_replacements[&candidate].fence_retiring_ingress(generation, &old)?;
        ingress_operation(|registry| {
            registry.remove(&previous);
            Ok(())
        })?;
        Ok(())
    }

    fn remove(&mut self, handle: u32) -> Result<(), SessionError> {
        if !self.sessions.contains_key(&handle) {
            return Ok(());
        }
        ingress_operation(|registry| {
            if let Some(service) = registry.remove(&handle) {
                service.close()?;
            }
            Ok(())
        })?;
        self.sessions.remove(&handle);
        self.generations.remove(&handle);
        if self.prepared_replacements.remove(&handle).is_some() {
            market_runner::discard_prepared_drive(handle)?;
        }
        market_runner::drop_drive(handle);
        Ok(())
    }

    fn step_update(&mut self, handle: u32) -> Result<EngineUpdate, StepUpdateError> {
        let session = self.sessions.get_mut(&handle).ok_or_else(|| {
            StepUpdateError::Operation(format!("invalid session handle: {handle}"))
        })?;
        use engine::session::runner::manual::{manual_next, ManualNextError, ManualStepError};
        let result = manual_next(session).map_err(|error| match error {
            ManualNextError::Civil(source) => civil_error_to_step_update_error(source.into_error()),
            ManualNextError::Step(ManualStepError::Readiness(source)) => {
                civil_error_to_step_update_error(source)
            }
            ManualNextError::Step(source) => {
                session_error_to_step_update_error(source.into_session_error())
            }
        });
        result.map_err(|error| match error {
            StepUpdateError::Fatal(failure) => {
                StepUpdateError::Fatal(Box::new((*failure).at_session(session)))
            }
            other => other,
        })
    }
}

use engine::session::authority::{failure_cause, failure_description};
pub use engine::session::authority::{FailureCause, FailureContext, HostFailure};

#[derive(Debug, PartialEq, Eq)]
enum StepUpdateError {
    Operation(String),
    Fatal(Box<HostFailure>),
}

impl std::fmt::Display for StepUpdateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Operation(message) => formatter.write_str(message),
            Self::Fatal(failure) => formatter.write_str(&failure.message),
        }
    }
}

fn step_update_error_to_js(error: StepUpdateError) -> JsValue {
    match error {
        StepUpdateError::Operation(message) => JsValue::from_str(&message),
        StepUpdateError::Fatal(failure) => to_js(&*failure).unwrap_or_else(|serialize_error| {
            let serialize_error = serialize_error
                .as_string()
                .unwrap_or_else(|| format!("{serialize_error:?}"));
            JsValue::from_str(&format!(
                "failed to serialize HostFailure {}: {}; original failure: {}",
                failure.code, serialize_error, failure.message
            ))
        }),
    }
}

fn session_error_to_step_update_error(error: SessionError) -> StepUpdateError {
    match error {
        SessionError::Step(fatal) => StepUpdateError::Fatal(Box::new(fatal.into())),
        SessionError::InvalidSave(ref fault)
            if fault.code == engine::error::SAVE_TARGET_DAY_NOT_READY =>
        {
            let (code, message) = failure_description(&error);
            StepUpdateError::Operation(format!("{code}: {message}"))
        }
        other => StepUpdateError::Operation(other.to_string()),
    }
}

fn session_error_to_js(error: SessionError) -> JsValue {
    step_update_error_to_js(session_error_to_step_update_error(error))
}

fn civil_error_to_step_update_error(error: SessionError) -> StepUpdateError {
    StepUpdateError::Fatal(Box::new(HostFailure::civil(error)))
}

/// 创建会话。setup 为 SessionSetup 的 JS 对象，seed 为种子。
/// 返回句柄 u32。失败（setup 非法）→ 抛 JsValue。
#[wasm_bindgen]
pub fn create_session(setup: JsValue, seed: u64) -> Result<u32, JsValue> {
    let setup: SessionSetup = serde_wasm_bindgen::from_value(setup)?;
    REGISTRY
        .with(|registry| registry.borrow_mut().create(setup, seed))
        .map_err(host_session_init_error_to_js)
}

/// Returns the next ordered protocol update.
///
/// A completed market day yields its full `CivilUpdate` barrier before another
/// tick can be committed; otherwise this advances one tick and returns a
/// validated one-frame `TickBatch`.
#[wasm_bindgen]
pub fn step(handle: u32) -> Result<JsValue, JsValue> {
    market_runner::require_compatibility_entry(handle).map_err(JsValue::from_str)?;
    let update = step_update(handle).map_err(step_update_error_to_js)?;
    to_js(&update)
}

fn step_update(handle: u32) -> Result<EngineUpdate, StepUpdateError> {
    REGISTRY.with(|registry| registry.borrow_mut().step_update(handle))
}

/// 显式安装当前 runtime 来源，并返回同步后的快照。
#[wasm_bindgen]
pub fn flush_runtime_sync(handle: u32) -> Result<JsValue, JsValue> {
    market_runner::require_compatibility_entry(handle).map_err(JsValue::from_str)?;
    with_session(handle, |session| {
        session.flush_now().map_err(|error| {
            step_update_error_to_js(StepUpdateError::Fatal(Box::new(error.into())))
        })?;
        to_js(&session.snapshot())
    })
}

/// 拉完整快照（首次连/重连/存档）。
#[wasm_bindgen]
pub fn snapshot(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |sess| to_js(&sess.snapshot()))
}

#[wasm_bindgen]
pub fn stock_catalog_view(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |session| to_js(&session.stock_catalog_view()))
}

#[wasm_bindgen]
pub fn company_catalog_view(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |session| {
        let catalog = session.company_catalog_view();
        match finish_company_catalog(session, catalog) {
            Ok(catalog) => to_js(&catalog),
            Err(failure) => Err(to_js(&failure)?),
        }
    })
}

fn finish_company_catalog(
    session: &ProtocolSession,
    catalog: Result<
        Vec<engine::session::CompanyCatalogEntry>,
        engine::session::CompanyCatalogViewError,
    >,
) -> Result<Vec<engine::session::CompanyCatalogEntry>, Box<HostFailure>> {
    catalog.map_err(|error| {
        let mut failure = HostFailure::catalog(
            &error,
            "company_catalog_view",
            "web-wasm.company_catalog_view",
        );
        if let Err(cleanup_error) = session.shared_ingress().close() {
            failure.cause = Some(Box::new(FailureCause {
                code: "CATALOG_INGRESS_CLOSE_FAILED",
                message: "目录故障后关闭 ingress 失败".to_owned(),
                cause: failure_cause(&cleanup_error),
            }));
        }
        failure.context.tick = Some(session.tick());
        failure.context.seq = Some(session.seq());
        failure.context.day = Some(session.day());
        Box::new(failure)
    })
}

#[wasm_bindgen]
pub fn prepare_public_baseline(handle: u32) -> Result<(), JsValue> {
    with_session(handle, |sess| {
        sess.prepare_public_baseline();
        Ok(())
    })
}

/// 高频运行快照：不复制 360 日历史，仅供日界刷新报价、昨收和账户状态。
#[wasm_bindgen]
pub fn runtime_snapshot(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |sess| to_js(&sess.runtime_snapshot()))
}

/// 当前 tick（已推进数）。
#[wasm_bindgen]
pub fn tick(handle: u32) -> Result<u64, JsValue> {
    with_session(handle, |sess| Ok(sess.tick()))
}

/// 当前交易日。
#[wasm_bindgen]
pub fn day(handle: u32) -> Result<u32, JsValue> {
    with_session(handle, |sess| Ok(sess.day()))
}

/// 当前自然日（ISO YYYY-MM-DD）。
#[wasm_bindgen]
pub fn civil_date(handle: u32) -> Result<String, JsValue> {
    with_session(handle, |sess| Ok(sess.civil_date().to_iso()))
}

/// Completes the current civil day and returns its ordered public events.
#[wasm_bindgen]
pub fn end_civil_day(handle: u32) -> Result<JsValue, JsValue> {
    market_runner::require_compatibility_entry(handle).map_err(JsValue::from_str)?;
    with_session(handle, |sess| {
        let report = sess.end_civil_day_update().map_err(|error| {
            step_update_error_to_js(StepUpdateError::Fatal(Box::new(
                HostFailure::civil(error).at_session(sess),
            )))
        })?;
        to_js(&EngineUpdate::CivilUpdate(Box::new(report)))
    })
}

/// 查询当前自然日已公开的公司报告页。
#[wasm_bindgen]
pub fn public_report_page(handle: u32, query: JsValue) -> Result<JsValue, JsValue> {
    let query: PublicReportQuery = serde_wasm_bindgen::from_value(query)?;
    with_session(handle, |sess| {
        let page: PublicReportPage = sess
            .query_public_reports(&query)
            .map_err(session_error_to_js)?;
        public_dto_to_js(&page)
    })
}

/// 按不可变十进制发布 ID 查询当前自然日可见的公开报告。
#[wasm_bindgen]
pub fn public_report_by_id(handle: u32, id: String) -> Result<JsValue, JsValue> {
    with_session(handle, |sess| {
        let report: PublicReportSummary =
            sess.public_report_by_id(id).map_err(session_error_to_js)?;
        public_dto_to_js(&report)
    })
}

/// 查询当前玩家的实时活动委托；仅读协议会话，不生成持久存档。
#[wasm_bindgen]
pub fn player_working_orders(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |session| {
        public_dto_to_js(&session.player_working_orders())
    })
}

#[wasm_bindgen]
pub fn query_stock_history(handle: u32, code: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |session| {
        let history = session
            .query_stock_history(engine::AccountId(0), &engine::StockId(code))
            .map_err(session_error_to_js)?;
        public_dto_to_js(&history)
    })
}

/// B2 查询面（W3 接线）：保留历史分页（query 已为数值 StockId wire 形态——
/// 主线程 host 归一层完成 code→id 翻译，ADR-0041）。
#[wasm_bindgen]
pub fn market_history(handle: u32, query: JsValue) -> Result<JsValue, JsValue> {
    let request: MarketHistoryRequest = serde_wasm_bindgen::from_value(query)?;
    with_session(handle, |session| {
        let page = session
            .query_market_history_for(AccountId(0), &request)
            .map_err(session_error_to_js)?;
        public_dto_to_js(&page)
    })
}

/// B2 查询面（W3 接线）：当日分钟K。
#[wasm_bindgen]
pub fn current_minute_history(handle: u32, query: JsValue) -> Result<JsValue, JsValue> {
    let request: CurrentMinuteHistoryRequest = serde_wasm_bindgen::from_value(query)?;
    with_session(handle, |session| {
        let response = session
            .query_current_minute_history_for(AccountId(0), &request)
            .map_err(session_error_to_js)?;
        public_dto_to_js(&response)
    })
}

/// B2 查询面（W3 接线）：个人交割历史分页。
#[wasm_bindgen]
pub fn personal_trade_history(handle: u32, query: JsValue) -> Result<JsValue, JsValue> {
    let request: PersonalTradeHistoryRequest = serde_wasm_bindgen::from_value(query)?;
    with_session(handle, |session| {
        let page = session
            .query_personal_trade_history(AccountId(0), request)
            .map_err(session_error_to_js)?;
        public_dto_to_js(&page)
    })
}

/// B2 补面（W3 接线）：本人交割单游标分页（降序、排他游标、100 条页）。
#[wasm_bindgen]
pub fn personal_trade_confirmations(
    handle: u32,
    before_receipt: Option<u64>,
) -> Result<JsValue, JsValue> {
    with_session(handle, |session| {
        let page = session.personal_trade_confirmations_page(AccountId(0), before_receipt);
        public_dto_to_js(&page)
    })
}

/// W3 指标源：Rust 分时均价单点（纯函数——u128 wire 域直算，不经 u64
/// 会话域转一道，杜绝静默截断）。
#[wasm_bindgen]
pub fn calculate_intraday_average(
    turnover_cents: String,
    trade_count: u64,
    volume_shares: u64,
) -> Result<JsValue, JsValue> {
    let turnover_cents = engine::parse_turnover_cents(&turnover_cents)
        .map_err(|error| JsValue::from_str(&format!("turnover_cents 无效：{error}")))?;
    let input = engine::IntradayAverageInput {
        turnover_cents,
        trade_count,
        volume_shares,
    };
    let average = engine::calculate_intraday_average_from_input(&input)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    to_js(&average)
}

/// W3 指标源：Rust 分时均价曲线（批量纯函数——单次 FFI 跨界）。
#[wasm_bindgen]
pub fn calculate_intraday_average_curve(samples: JsValue) -> Result<JsValue, JsValue> {
    let samples: Vec<engine::IntradayAverageInput> = serde_wasm_bindgen::from_value(samples)?;
    let curve = engine::calculate_intraday_average_curve(&samples)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    to_js(&curve)
}

#[wasm_bindgen]
pub fn initial_allocation(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |session| {
        let allocation = session.initial_allocation().map_err(session_error_to_js)?;
        public_dto_to_js(&allocation)
    })
}

#[wasm_bindgen]
pub fn market_monitor(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |session| {
        let monitor = session.market_monitor().map_err(session_error_to_js)?;
        public_dto_to_js(&monitor)
    })
}

#[wasm_bindgen]
pub fn calculate_indicators(prices: Vec<f64>, candles: JsValue) -> Result<JsValue, JsValue> {
    let candles: Vec<engine::indicators::OhlcBar> = serde_wasm_bindgen::from_value(candles)?;
    let indicators = engine::indicators::calculate_indicators(&prices, &candles, None)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    to_js(&indicators)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostCapabilities {
    npc_decision_diagnostics: bool,
    /// W3 指标源能力面（B2 补面后 VWAP 纯函数可算——恒 true，Rust 侧无
    /// 构建形态门）。
    indicator_capabilities: IndicatorCapabilities,
    /// W3 个人交割历史查询能力（B2 查询面已接）。
    personal_trade_history: bool,
    /// 新局可选功能声明：前端设置菜单据此禁用未支持的选项。
    new_game_features: engine::features::NewGameFeatureSupport,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IndicatorCapabilities {
    intraday_average: bool,
    macd: bool,
    price_kdj: bool,
    candle_kdj: bool,
}

#[wasm_bindgen]
pub fn host_capabilities() -> Result<JsValue, JsValue> {
    to_js(&HostCapabilities {
        npc_decision_diagnostics: cfg!(all(feature = "simulation-diagnostics", debug_assertions)),
        indicator_capabilities: IndicatorCapabilities {
            intraday_average: true,
            macd: true,
            price_kdj: true,
            candle_kdj: true,
        },
        personal_trade_history: true,
        new_game_features: engine::features::new_game_feature_support(),
    })
}

/// 返回后端权威的新游戏初始化设置 Schema（前端通用渲染器据此渲染）。
#[wasm_bindgen]
pub fn new_game_setup_schema() -> Result<JsValue, JsValue> {
    to_js(&engine::setup_schema::new_game_setup_schema())
}

/// 将前端提交的通用初始化字段值严格校验并解析为权威 `SessionSetup`。
#[wasm_bindgen]
pub fn resolve_new_game_setup(base_setup: JsValue, values: JsValue) -> Result<JsValue, JsValue> {
    let base: SessionSetup = serde_wasm_bindgen::from_value(base_setup)
        .map_err(|error| JsValue::from_str(&format!("解析基础 SessionSetup 失败：{error}")))?;
    let map: std::collections::BTreeMap<String, engine::setup_schema::SetupFieldValue> =
        serde_wasm_bindgen::from_value(values)
            .map_err(|error| JsValue::from_str(&format!("解析初始化选项值失败：{error}")))?;
    match engine::setup_schema::resolve_new_game_setup(base, &map) {
        Ok(resolved) => to_js(&resolved),
        Err(validation_error) => Err(to_js(&validation_error)?),
    }
}

#[cfg(all(feature = "simulation-diagnostics", debug_assertions))]
#[wasm_bindgen]
pub fn npc_decision_trace(handle: u32, account: u64) -> Result<JsValue, JsValue> {
    with_session(handle, |session| {
        to_js(&session.npc_decision_diagnostics(AccountId(account)))
    })
}

/// 玩家入队意图（player 固定 AccountId(0)，单机纯前端）。intent 为 Intent 的 JS 对象。
#[wasm_bindgen]
pub fn enqueue(handle: u32, intent: JsValue) -> Result<(), JsValue> {
    market_runner::require_write(handle)?;
    let intent: Intent = serde_wasm_bindgen::from_value(intent)?;
    with_session(handle, |sess| {
        sess.enqueue_player_intent(AccountId(0), intent)
            .map_err(session_error_to_js)
    })
}

/// 预约 tick 步长与竞价窗口切换（日内对齐时间颗粒度后自动热切换，否则次日日结后生效）。
#[wasm_bindgen]
pub fn schedule_next_day_tick_timing(
    handle: u32,
    ticks_per_day: u64,
    auction_ticks: u64,
    closing_auction_ticks: u64,
) -> Result<JsValue, JsValue> {
    market_runner::require_write(handle)?;
    let timing = engine::DayTickTiming {
        ticks_per_day,
        auction_ticks,
        closing_auction_ticks,
    };
    with_session(handle, |sess| {
        sess.schedule_next_day_timing(timing)
            .map_err(session_error_to_js)?;
        to_js(&sess.snapshot_day_timing())
    })
}

/// 读取当前会话的日内 tick 布局与待生效切换状态（供热切换后同步前端时间轴）。
#[wasm_bindgen]
pub fn read_day_timing(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |sess| to_js(&sess.snapshot_day_timing()))
}

#[wasm_bindgen]
pub fn ingress_token(handle: u32) -> Result<u32, JsValue> {
    with_session(handle, |_| Ok(handle))
}

#[wasm_bindgen]
pub fn ingress_enqueue(token: u32, intent: JsValue) -> Result<(), JsValue> {
    let intent: Intent = serde_wasm_bindgen::from_value(intent)?;
    let service = ingress_operation(|registry| {
        registry.get(&token).cloned().ok_or_else(|| {
            // 1303：ingress token 已关闭或不存在；ctx[0]=token。
            SessionError::ResourceLimit(engine::error::ValidationFault::new(
                1303,
                vec![u64::from(token)],
            ))
        })
    })
    .map_err(session_error_to_js)?;
    service
        .enqueue_player_intent(AccountId(0), intent)
        .map_err(session_error_to_js)
}

/// 销毁会话（释放内存）。
#[wasm_bindgen]
pub fn drop_session(handle: u32) -> Result<(), JsValue> {
    REGISTRY
        .with(|r| r.borrow_mut().remove(handle))
        .map_err(session_error_to_js)
}

/// 消费指定 session 的 Rust owner；不证明同 memory 其他 session 或 child 已退出。
#[wasm_bindgen]
pub fn shutdown_session(handle: u32) -> Result<JsValue, JsValue> {
    match REGISTRY.with(|registry| registry.borrow_mut().shutdown(handle)) {
        Ok(report) => serde_wasm_bindgen::to_value(&shutdown::SessionShutdownReply {
            handle,
            result: report,
        })
        .map_err(|error| JsValue::from_str(&format!("shutdown 成功事实序列化失败：{error}"))),
        Err(failure) => {
            let wire = serde_wasm_bindgen::to_value(&shutdown::SessionShutdownReply {
                handle,
                result: &failure,
            })
            .map_err(|error| {
                JsValue::from_str(&format!(
                    "shutdown 失败事实序列化失败：{error}；原错误={failure:?}"
                ))
            })?;
            Err(wire)
        }
    }
}

/// 返回最近完成自然日的存档候选；首个日终完成前返回错误。
#[wasm_bindgen]
pub fn save(handle: u32) -> Result<JsValue, JsValue> {
    with_session(handle, |sess| {
        let slot = sess.save().map_err(session_error_to_js)?;
        save_to_js(&slot)
    })
}

/// 仅捕获指定 CivilUpdate seq 与 settledDate 对应的已完成日终候选。
#[wasm_bindgen]
pub fn save_candidate(handle: u32, key: JsValue) -> Result<JsValue, JsValue> {
    let key: SaveCandidateKey = serde_wasm_bindgen::from_value(key)?;
    with_session(handle, |sess| {
        let slot = sess.save_candidate(&key).map_err(session_error_to_js)?;
        save_to_js(&slot)
    })
}

/// 从存档恢复（精确到天）。返回新句柄。
#[wasm_bindgen]
pub fn restore(save_slot: JsValue) -> Result<u32, JsValue> {
    let slot: SaveSlot = serde_wasm_bindgen::from_value(save_slot)?;
    REGISTRY
        .with(|registry| registry.borrow_mut().restore(&slot))
        .map_err(host_session_init_error_to_js)
}

#[wasm_bindgen]
pub fn restore_json(save_json: String) -> Result<u32, JsValue> {
    let slot: SaveSlot =
        serde_json::from_str(&save_json).map_err(|error| JsValue::from_str(&error.to_string()))?;
    REGISTRY
        .with(|registry| registry.borrow_mut().restore(&slot))
        .map_err(host_session_init_error_to_js)
}

/// 可失败的 Drive/发布端准备必须先于旧 writer 的撤销，尚不改变旧 authority。
#[wasm_bindgen]
pub fn prepare_session_replacement(
    previous: u32,
    candidate: u32,
    generation: u64,
) -> Result<(), JsValue> {
    let plan = REGISTRY.with(|registry| {
        let registry = registry.borrow();
        if generation >= 9_007_199_254_740_991
            || previous == candidate
            || registry.generations.get(&previous) != Some(&generation)
            || !registry.sessions.contains_key(&candidate)
        {
            return Err(session_error_to_js(SessionError::InvalidSave(
                engine::ValidationFault::bare(1290),
            )));
        }
        engine::session::replacement::ReplacementPlan::prepare(generation)
            .map_err(session_error_to_js)
    })?;
    market_runner::prepare_replacement_drive(previous, candidate)?;
    REGISTRY.with(|registry| {
        registry
            .borrow_mut()
            .prepared_replacements
            .insert(candidate, plan);
    });
    Ok(())
}

/// 撤销旧归档之前的不可逆 fence；独立 intake 旧 capability 同时失效。
#[wasm_bindgen]
pub fn fence_session_replacement(
    previous: u32,
    candidate: u32,
    generation: u64,
) -> Result<(), JsValue> {
    REGISTRY
        .with(|registry| {
            registry
                .borrow_mut()
                .fence_replacement(previous, candidate, generation)
        })
        .map_err(session_error_to_js)?;
    market_runner::fence_replacement_drive(previous)
}

/// Browser 只搬运已准备的句柄；换代与旧入口失效由共享 Rust 围栏决定。
#[wasm_bindgen]
pub fn commit_session_replacement(
    previous: u32,
    candidate: u32,
    generation: u64,
) -> Result<u64, JsValue> {
    REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        let reject = || SessionError::InvalidSave(engine::ValidationFault::bare(1290));
        // JS number 是本地 handle 槽的编码边界，拒绝不可精确返回的下一代。
        if generation >= 9_007_199_254_740_991
            || previous == candidate
            || registry.generations.get(&previous) != Some(&generation)
        {
            return Err(session_error_to_js(reject()));
        }
        let plan = registry
            .prepared_replacements
            .get(&candidate)
            .copied()
            .ok_or_else(|| session_error_to_js(reject()))?;
        plan.require_current(generation)
            .map_err(session_error_to_js)?;
        let next_ingress = registry
            .sessions
            .get(&candidate)
            .ok_or_else(|| session_error_to_js(reject()))?
            .shared_ingress();
        let old_ingress = registry
            .sessions
            .get(&previous)
            .ok_or_else(|| session_error_to_js(reject()))?
            .shared_ingress();
        let mut binding = (generation, old_ingress);
        plan.install_ingress(&mut binding, next_ingress)
            .map_err(session_error_to_js)?;
        let mut current = previous;
        let mut current_generation = generation;
        plan.commit(&mut current, &mut current_generation, candidate)
            .expect("同一 registry 借用中的计划不能过期");
        registry.generations.remove(&previous);
        registry.prepared_replacements.remove(&candidate);
        registry.generations.insert(current, current_generation);
        market_runner::commit_replacement_generation(current, current_generation);
        Ok(current_generation)
    })
}

/// 消费初始化时已解码并预检的唯一完整存档。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn restore_prepared() -> Result<u32, JsValue> {
    let slot = PREPARED_RESTORE
        .with(|prepared| prepared.borrow_mut().take())
        .map_err(JsValue::from_str)?;
    REGISTRY
        .with(|registry| registry.borrow_mut().restore(&slot))
        .map_err(host_session_init_error_to_js)
}

/// 取消尚未消费的初始恢复并释放存档。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn clear_prepared_restore() {
    PREPARED_RESTORE.with(|prepared| prepared.borrow_mut().clear());
}

// ---------------------------------------------------------------------------
// R4a 阶段 2：wasm 线程门面槽协议导出面（设计 §12-14）。
//
// 仅 wasm32 编译（native 上 facade 运行时不存在）。宿主以共享 memory 实例化模块后，
// 调用 facade_slot_init_for_setup/for_restore_json，由它们按拓扑或存档前缀调用
// facade_slot_init。生产线程经 env.pal_submit 交给 R+C 池，槽位布局仍用于
// bootstrap 和诊断。facade_child_trampoline 仅供兼容协议使用。
// ---------------------------------------------------------------------------

/// facade 运行时初始化：容量 = 2×(G+N+2)（宿主按实际并行参数传入，不写死）。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn facade_slot_init(capacity: u32) -> Result<(), JsValue> {
    // engine 单线程期先锚定共享 ORIGIN，之后才允许 child/ingress 首次取时。
    let _ = libos::clock::Instant::now();
    libos::thread_facade::init_wasm_facade(capacity).map_err(JsValue::from_str)
}

#[cfg(any(target_family = "wasm", test))]
fn facade_slot_capacity_for_topology(groups: usize, desks: usize) -> Result<u32, &'static str> {
    let groups = u32::try_from(groups).map_err(|_| "facade topology 的 G 超出 u32 范围")?;
    let desks = u32::try_from(desks).map_err(|_| "facade topology 的 N 超出 u32 范围")?;
    let capacity = groups
        .checked_add(desks)
        .and_then(|count| count.checked_add(2))
        .and_then(|count| count.checked_mul(2))
        // 同一 Memory 的 Reclaimer 在换代期间继续存在，只需一个额外 slot。
        .and_then(|count| count.checked_add(1))
        .ok_or("facade topology 容量计算超出 u32 范围")?;
    if capacity > libos::thread_facade::FACADE_SLOT_MAX_CAPACITY {
        return Err("facade topology 容量超出既有 arena 的 2^20 slot 上限");
    }
    Ok(capacity)
}

#[cfg(any(target_family = "wasm", test))]
#[derive(Debug)]
enum RestoreFacadeInitError {
    Decode(serde_json::Error),
    WasmRuntimeRequired(WasmRuntimeRequired),
    Topology(SessionError),
    Capacity(
        #[cfg_attr(
            all(test, not(target_family = "wasm")),
            expect(
                dead_code,
                reason = "native test 不编译 WASM 恢复导出；该载荷由原 WASM 错误映射读取"
            )
        )]
        &'static str,
    ),
}

/// 按完整 SaveSlot JSON 校验构造前缀并计算 slot 容量；不分配 arena 或完成恢复。
#[cfg(test)]
fn facade_slot_capacity_for_restore_json(save_json: &str) -> Result<u32, RestoreFacadeInitError> {
    Ok(decode_restore_and_capacity(
        serde_json::from_str(save_json),
        HostRuntimeTopology::Standard,
    )?
    .1)
}

#[cfg(any(target_family = "wasm", test))]
fn decode_gzip_slot(bytes: &[u8]) -> serde_json::Result<SaveSlot> {
    // 逐段解压送入 serde，避免整档 JSON 同时占用 JS 字符串和 WASM 线性内存。
    let decoder = flate2::read::MultiGzDecoder::new(bytes);
    serde_json::from_reader(std::io::BufReader::with_capacity(64 * 1024, decoder))
}

#[cfg(any(target_family = "wasm", test))]
fn decode_restore_and_capacity(
    decoded: serde_json::Result<SaveSlot>,
    topology: HostRuntimeTopology,
) -> Result<(SaveSlot, u32), RestoreFacadeInitError> {
    let save = decoded.map_err(RestoreFacadeInitError::Decode)?;
    require_wasm_wait_ready().map_err(RestoreFacadeInitError::WasmRuntimeRequired)?;
    let (_, desks) = save
        .restore_runtime_topology()
        .map_err(RestoreFacadeInitError::Topology)?;
    let capacity = facade_slot_capacity_for_topology(topology.group_count(), desks)
        .map_err(RestoreFacadeInitError::Capacity)?;
    Ok((save, capacity))
}

#[cfg(any(target_family = "wasm", test))]
#[derive(Default)]
struct PreparedRestore {
    slot: Option<SaveSlot>,
}

#[cfg(any(target_family = "wasm", test))]
impl PreparedRestore {
    #[cfg(test)]
    fn prepare(
        &mut self,
        json: &str,
        initialize: impl FnOnce(u32) -> Result<(), &'static str>,
    ) -> Result<u32, RestoreFacadeInitError> {
        self.prepare_with_topology(
            || serde_json::from_str(json),
            HostRuntimeTopology::Standard,
            initialize,
        )
    }

    fn prepare_with_topology(
        &mut self,
        decode: impl FnOnce() -> serde_json::Result<SaveSlot>,
        topology: HostRuntimeTopology,
        initialize: impl FnOnce(u32) -> Result<(), &'static str>,
    ) -> Result<u32, RestoreFacadeInitError> {
        if self.slot.is_some() {
            return Err(RestoreFacadeInitError::Capacity("已存在待消费的恢复档"));
        }
        let (slot, capacity) = decode_restore_and_capacity(decode(), topology)?;
        initialize(capacity).map_err(RestoreFacadeInitError::Capacity)?;
        self.slot = Some(slot);
        Ok(capacity)
    }
    fn take(&mut self) -> Result<SaveSlot, &'static str> {
        self.slot.take().ok_or("没有待消费的恢复档")
    }
    fn clear(&mut self) {
        self.slot = None;
    }
}

#[cfg(target_family = "wasm")]
thread_local! { static PREPARED_RESTORE: RefCell<PreparedRestore> = RefCell::new(PreparedRestore::default()); }

#[cfg(any(target_family = "wasm", test))]
fn initialization_runtime_topology(
    parity_groups: Option<u32>,
) -> Result<HostRuntimeTopology, &'static str> {
    match parity_groups {
        None => Ok(HostRuntimeTopology::Standard),
        Some(2) => Ok(HostRuntimeTopology::TwoGroupParity),
        Some(_) => Err("WASM 对照组数只能是 2 或不设置"),
    }
}

#[cfg(target_family = "wasm")]
fn init_facade_for_topology(capacity: u32, topology: HostRuntimeTopology) -> Result<(), JsValue> {
    facade_slot_init(capacity)?;
    // 分配成功后只把已验证的拓扑绑定到唯一 engine owner；同实例读档复用。
    REGISTRY.with(|registry| registry.borrow_mut().runtime_topology = topology);
    Ok(())
}

/// 仅按经过完整校验的默认 new setup 初始化 facade 槽；不创建 Session 或 World。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn facade_slot_init_for_setup(
    setup: JsValue,
    parity_groups: Option<u32>,
) -> Result<(), JsValue> {
    let setup: SessionSetup = serde_wasm_bindgen::from_value(setup)?;
    let topology = initialization_runtime_topology(parity_groups).map_err(JsValue::from_str)?;
    require_wasm_wait_ready().map_err(|error| JsValue::from_str(&error.to_string()))?;
    let (_, desks) = setup
        .default_new_runtime_topology()
        .map_err(session_error_to_js)?;
    let capacity = facade_slot_capacity_for_topology(topology.group_count(), desks)
        .map_err(JsValue::from_str)?;
    init_facade_for_topology(capacity, topology)
}

/// 仅按完整存档的构造前缀初始化 slot；不创建或登记会话，成功不表示完整恢复成功。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn facade_slot_init_for_restore_json(
    save_json: String,
    parity_groups: Option<u32>,
) -> Result<(), JsValue> {
    init_for_restore(|| serde_json::from_str(&save_json), parity_groups)
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn facade_slot_init_for_restore_gzip(
    bytes: &[u8],
    parity_groups: Option<u32>,
) -> Result<(), JsValue> {
    init_for_restore(|| decode_gzip_slot(bytes), parity_groups)
}

#[cfg(target_family = "wasm")]
fn init_for_restore(
    decode: impl FnOnce() -> serde_json::Result<SaveSlot>,
    parity_groups: Option<u32>,
) -> Result<(), JsValue> {
    let topology = initialization_runtime_topology(parity_groups).map_err(JsValue::from_str)?;
    let capacity = PREPARED_RESTORE
        .with(|prepared| {
            prepared
                .borrow_mut()
                .prepare_with_topology(decode, topology, |_| Ok(()))
        })
        .map_err(|error| match error {
            RestoreFacadeInitError::Decode(error) => JsValue::from_str(&error.to_string()),
            RestoreFacadeInitError::WasmRuntimeRequired(error) => {
                JsValue::from_str(&error.to_string())
            }
            RestoreFacadeInitError::Topology(error) => session_error_to_js(error),
            RestoreFacadeInitError::Capacity(error) => JsValue::from_str(error),
        })?;
    if let Err(error) = init_facade_for_topology(capacity, topology) {
        clear_prepared_restore();
        return Err(error);
    }
    Ok(())
}

#[cfg(any(test, feature = "serde-browser-tests"))]
#[path = "../../../packages/engine/tests/publications/session_fixture.rs"]
mod session_fixture;

#[cfg(test)]
mod facade_restore_json_tests;

#[cfg(test)]
mod facade_slot_capacity_tests {
    use super::{facade_slot_capacity_for_topology, initialization_runtime_topology};

    #[test]
    fn only_explicit_two_group_fixture_changes_topology_and_slot_capacity() {
        let standard = initialization_runtime_topology(None).unwrap();
        let parity = initialization_runtime_topology(Some(2)).unwrap();
        assert_eq!(
            facade_slot_capacity_for_topology(standard.group_count(), 2),
            Ok(11)
        );
        assert_eq!(
            facade_slot_capacity_for_topology(parity.group_count(), 2),
            Ok(13)
        );
        for rejected in [0, 1, 3, u32::MAX] {
            assert!(initialization_runtime_topology(Some(rejected)).is_err());
        }
    }

    #[test]
    fn facade_slot_capacity_matches_default_new_formula() {
        for (desks, expected) in [(1, 9), (3, 13)] {
            assert_eq!(facade_slot_capacity_for_topology(1, desks), Ok(expected));
        }
    }

    #[test]
    fn facade_slot_capacity_accepts_existing_arena_maximum_without_allocating() {
        assert_eq!(
            facade_slot_capacity_for_topology(1, 524_284),
            Ok((1 << 20) - 1)
        );
    }

    #[test]
    fn facade_slot_capacity_rejects_first_value_above_existing_arena_maximum() {
        assert!(facade_slot_capacity_for_topology(1, 524_285).is_err());
    }

    #[test]
    fn facade_slot_capacity_rejects_addition_and_multiplication_overflow() {
        assert!(facade_slot_capacity_for_topology(u32::MAX as usize, 1).is_err());
        assert!(facade_slot_capacity_for_topology((u32::MAX / 2) as usize, 0).is_err());
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn facade_slot_capacity_rejects_narrowing_before_arithmetic() {
        let outside_u32 = u32::MAX as usize + 1;
        assert!(facade_slot_capacity_for_topology(outside_u32, 1).is_err());
        assert!(facade_slot_capacity_for_topology(1, outside_u32).is_err());
    }
}

#[cfg(target_family = "wasm")]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FacadeSlotLayout {
    base_addr: u32,
    header_words: u32,
    slot_stride: u32,
    join_stride: u32,
    capacity: u32,
    gen_bits: u32,
}

/// 共享字区布局（宿主建 Int32Array 视图的锚；wasm32 地址为 u32 域）。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn facade_slot_layout() -> Result<JsValue, JsValue> {
    let info = libos::thread_facade::facade_layout()
        .map_err(|error| JsValue::from_str(&format!("facade_slot_layout 失败：{error}")))?;
    to_js(&FacadeSlotLayout {
        base_addr: info.base_addr,
        header_words: info.header_words,
        slot_stride: info.slot_stride,
        join_stride: info.join_stride,
        capacity: info.capacity,
        gen_bits: info.gen_bits,
    })
}

/// 子 Worker trampoline 入口（W1-W3）：0=Ran、1=Superseded；协议违约 panic
/// ⇒ trap ⇒ 宿主 D5（§8.2.2）。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn facade_child_trampoline(slot: u32, gen: u32, worker_id: u32) -> u32 {
    libos::thread_facade::child_trampoline(slot, gen, worker_id)
}

/// wasm 收件显式一次初始化：四参数单位均为微秒；无默认策略，不允许同 memory 重置。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn init_wasm_wait(
    spin_us: u32,
    quiet_us: u32,
    fine_us: u32,
    coarse_us: u32,
) -> Result<(), JsValue> {
    libos::wait::init_wasm_wait(spin_us, quiet_us, fine_us, coarse_us)
        .map_err(|error| JsValue::from_str(&error))
}

/// 浏览器胶水的 wire DTO；LibOS 只暴露底层共享字布局，不依赖序列化。
#[cfg(target_family = "wasm")]
#[derive(serde::Serialize)]
struct WasmWaitWordLayout {
    address: u32,
    bytes: u32,
}

#[cfg(target_family = "wasm")]
fn serialize_wait_layout(
    kind: &str,
    layout: Result<libos::wait::WaitWordLayout, String>,
) -> Result<JsValue, JsValue> {
    let libos::wait::WaitWordLayout { address, bytes } =
        layout.map_err(|error| JsValue::from_str(&error))?;
    serde_wasm_bindgen::to_value(&WasmWaitWordLayout { address, bytes })
        .map_err(|error| JsValue::from_str(&format!("wasm {kind} 布局序列化失败：{error}")))
}

/// 返回同一 memory 的单向宿主 abort 字布局；只允许 Uint8Array 原子写入 1，bytes 必须为 1。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn wasm_wait_abort_layout() -> Result<JsValue, JsValue> {
    serialize_wait_layout("abort", libos::wait::wasm_wait_abort_layout())
}

/// 返回同一 memory 的单向 Worker 死亡字布局；宿主只能观察，不能写入。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn wasm_wait_death_layout() -> Result<JsValue, JsValue> {
    serialize_wait_layout("death", libos::wait::wasm_wait_death_layout())
}

/// WASM 主 Worker 的预登记记录；身份值在单个共享 memory 内唯一。
#[cfg(target_family = "wasm")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct TombstonePrimaryRecord {
    worker_id: u32,
    address: u32,
}

#[cfg(target_family = "wasm")]
#[derive(serde::Serialize)]
struct TombstoneDeathWord {
    address: u32,
    bytes: u32,
}

#[cfg(target_family = "wasm")]
#[derive(serde::Serialize)]
struct TombstonePrimaryLayout {
    primary: TombstonePrimaryRecord,
    ingress: TombstonePrimaryRecord,
    publisher: TombstonePrimaryRecord,
    death: TombstoneDeathWord,
}

/// 在 setup/restore 前初始化并绑定 primary 的主 Worker tombstone。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn wasm_tombstone_init_primary() -> Result<JsValue, JsValue> {
    let (primary, ingress, publisher, death) =
        libos::thread_facade::init_tombstone_primary().map_err(JsValue::from_str)?;
    let layout = TombstonePrimaryLayout {
        primary: TombstonePrimaryRecord {
            worker_id: 0,
            address: primary,
        },
        ingress: TombstonePrimaryRecord {
            worker_id: u32::MAX,
            address: ingress,
        },
        publisher: TombstonePrimaryRecord {
            worker_id: u32::MAX - 1,
            address: publisher,
        },
        death: TombstoneDeathWord {
            address: death,
            bytes: 4,
        },
    };
    serde_wasm_bindgen::to_value(&layout)
        .map_err(|error| JsValue::from_str(&format!("主 Worker tombstone 布局序列化失败：{error}")))
}

/// ingress 启动后、业务调用前绑定同一 memory 预登记的记录。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn wasm_tombstone_bind_ingress(address: u32, worker_id: u32) -> Result<(), JsValue> {
    libos::thread_facade::bind_tombstone_ingress(address, worker_id).map_err(JsValue::from_str)
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn wasm_tombstone_bind_publisher(address: u32, worker_id: u32) -> Result<(), JsValue> {
    libos::thread_facade::bind_tombstone_publisher(address, worker_id).map_err(JsValue::from_str)
}

// ---------------------------------------------------------------------------
// 验证专用入口（feature = verification-harness；正式产物零暴露）。
//
// 正式产品通过 `World` 的组/交易部构造调用 `WorkerHandle::spawn_ready`；
// 验证入口另行导出，便于在 `verification-harness` 下保持请求者链路存活并做
// 双 Worker 闭环。构建这些验证入口时须显式启用 `verification-harness` feature；
// 正式产物不包含它们。
// ---------------------------------------------------------------------------

/// 验证：保持旧入口可重复 spawn/join 的常量闭包合同。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_facade_spawn(ack_timeout_ms: u32) -> Result<u32, JsValue> {
    let handle = libos::thread_facade::Builder::new()
        .name("verification-spawn".to_owned())
        .spawn(|| 0x5A5Au32)
        .map_err(|error| JsValue::from_str(&format!("verification_facade_spawn 失败：{error}")))?;
    // JoinHandle 必须存活到 join；返回 join 槽索引供宿主侧 join。
    let index = u32::MAX; // R+C 句柄没有 arena 槽号。
    FACADE_VERIFY_HANDLES.with(|slot| {
        let mut store = slot.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str(
                "verification_facade_spawn：已有在途句柄（验证入口一次只允许一个）",
            ));
        }
        *store = Some(handle);
        let _ = ack_timeout_ms; // 预留：门面当前固定 SPAWN_ACK_TIMEOUT_MS
        Ok(index)
    })
}

/// 验证 release WASM 的真实 panic 与 hard trap；正式产物不暴露此入口。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_facade_spawn_death(mode: u32) -> Result<u32, JsValue> {
    if mode > 2 {
        return Err(JsValue::from_str("未知 death fixture"));
    }
    FACADE_VERIFY_HANDLES.with(|slot| {
        if slot.borrow().is_some() {
            return Err(JsValue::from_str("verification death：已有在途句柄"));
        }
        Ok(())
    })?;
    libos::thread_facade::verification_spawn_detached_death(mode)
        .map_err(|error| JsValue::from_str(&error))?;
    FACADE_VERIFY_DEATH.with(|slot| *slot.borrow_mut() = Some(mode));
    Ok(u32::MAX) // R+C 句柄没有 arena 槽号。
}

/// 验证：发起一次槽协议 spawn（请求者侧 H1-H5），返回 join 句柄索引。
/// 闭包忠实执行一次并返回常量，用于验证 W1-W3 与 join 取回。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_facade_spawn_probed(ack_timeout_ms: u32) -> Result<u32, JsValue> {
    verification_begin_probe()?;
    verification_capture_probe(0);
    let handle = libos::thread_facade::Builder::new()
        .name("verification-spawn".to_owned())
        .spawn(|| {
            verification_capture_probe(1);
            0x5A5Au32
        })
        .map_err(|error| JsValue::from_str(&format!("verification_facade_spawn 失败：{error}")))?;
    // JoinHandle 必须存活到 join；返回 join 槽索引供宿主侧 join。
    let index = u32::MAX; // R+C 句柄没有 arena 槽号。
    FACADE_VERIFY_HANDLES.with(|slot| {
        let mut store = slot.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str(
                "verification_facade_spawn：已有在途句柄（验证入口一次只允许一个）",
            ));
        }
        *store = Some(handle);
        let _ = ack_timeout_ms; // 预留：门面当前固定 SPAWN_ACK_TIMEOUT_MS
        Ok(index)
    })
}

/// 验证：外层 child 同步 spawn/join grandchild；主线程必须独立接收嵌套 H5。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_facade_spawn_nested() -> Result<u32, JsValue> {
    verification_begin_probe()?;
    verification_capture_probe(0);
    let handle = libos::thread_facade::Builder::new()
        .name("verification-outer".to_owned())
        .spawn(|| {
            verification_capture_probe(1);
            libos::thread_facade::Builder::new()
                .name("verification-inner".to_owned())
                .spawn(|| {
                    verification_capture_probe(2);
                    0x5A5Au32
                })
                .expect("verification nested spawn 失败")
                .join()
                .expect("verification nested join 失败")
        })
        .map_err(|error| JsValue::from_str(&format!("verification nested spawn 失败：{error}")))?;
    let index = u32::MAX; // R+C 句柄没有 arena 槽号。
    FACADE_VERIFY_HANDLES.with(|slot| {
        let mut store = slot.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str("verification nested spawn：已有在途句柄"));
        }
        *store = Some(handle);
        Ok(index)
    })
}

// 固定三个角色记录，仅供验证读取；不形成运行时调度/业务状态或新生产 import。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
static FACADE_VERIFY_PROBES: [AtomicU32; 15] = [const { AtomicU32::new(0) }; 15];

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
static FACADE_VERIFY_PROBE_STARTED: AtomicU32 = AtomicU32::new(0);

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
fn verification_begin_probe() -> Result<(), JsValue> {
    FACADE_VERIFY_PROBE_STARTED
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| ())
        .map_err(|_| JsValue::from_str("verification probe 每实例只允许一轮；请创建独立实例"))
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
thread_local! {
    static FACADE_VERIFY_TLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
fn verification_capture_probe(index: usize) {
    assert!(
        index < 3,
        "verification probe 超出 engine/child/grandchild 范围"
    );
    let marker = 0x5A5Au32;
    let stack_addr = &marker as *const u32 as u32;
    let now = libos::clock::Instant::now();
    let monotonic = libos::clock::Instant::now() >= now;
    FACADE_VERIFY_TLS.with(|cell| {
        let previous = cell.replace(marker);
        for (offset, value) in [
            stack_addr,
            cell as *const _ as u32,
            previous,
            marker,
            u32::from(monotonic),
        ]
        .into_iter()
        .enumerate()
        {
            FACADE_VERIFY_PROBES[index * 5 + offset].store(value, Ordering::Release);
        }
    });
}

/// 验证：读取 engine/child/grandchild 的 stack/TLS 地址、TLS 前后值与 clock 单调标记。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_facade_probe() -> Result<JsValue, JsValue> {
    let probes: Vec<u32> = FACADE_VERIFY_PROBES
        .iter()
        .map(|value| value.load(Ordering::Acquire))
        .collect();
    to_js(&probes)
}

/// 验证：join 上一次 verification_facade_spawn 并返回 u32 结果。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_facade_join() -> Result<u32, JsValue> {
    if let Some(_mode) = FACADE_VERIFY_DEATH.with(|slot| slot.borrow_mut().take()) {
        let deadline = libos::clock::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some((code, _, _)) = libos::thread_facade::verification_pool_fault() {
                let kind = if code == 4 { "HARDTRAP" } else { "PANIC" };
                return Err(JsValue::from_str(&format!("FACADE_DEAD_{kind}:0x{code:X}")));
            }
            if libos::clock::Instant::now() >= deadline {
                return Err(JsValue::from_str("verification death 等待池故障超时"));
            }
            libos::thread_facade::sleep_current(std::time::Duration::from_millis(1));
        }
    }
    let handle = FACADE_VERIFY_HANDLES.with(|slot| slot.borrow_mut().take());
    let handle = handle.ok_or_else(|| JsValue::from_str("verification_facade_join：无在途句柄"))?;
    handle
        .join()
        .map_err(|error| JsValue::from_str(&format!("verification_facade_join 失败：{error}")))
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
thread_local! {
    static FACADE_VERIFY_HANDLES: RefCell<Option<libos::thread_facade::JoinHandle<u32>>> =
        const { RefCell::new(None) };
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
thread_local! {
    static FACADE_VERIFY_DEATH: RefCell<Option<u32>> = const { RefCell::new(None) };
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
thread_local! {
    static WORLD_STOP_PROBE: RefCell<Option<Box<engine::runtime::world::WorldStopProbe>>> =
        const { RefCell::new(None) };
}

/// 验证专用：每个独立engine实例仅准备一个短World case及其共享阶段观测字。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_world_stop_prepare(mode: u32) -> Result<u32, JsValue> {
    WORLD_STOP_PROBE.with(|store| {
        let mut store = store.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str("World stop probe已准备，必须换独立实例"));
        }
        let probe = Box::new(
            engine::runtime::world::WorldStopProbe::new(mode)
                .map_err(|error| JsValue::from_str(&error))?,
        );
        let address = probe.address();
        *store = Some(probe);
        Ok(address)
    })
}

/// 验证专用：同一dispatcher调用真实World构造、永久停止及join；不创建GameSession。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_world_stop_run(mode: u32) -> Result<String, JsValue> {
    WORLD_STOP_PROBE.with(|store| {
        let store = store.borrow();
        let probe = store
            .as_ref()
            .ok_or_else(|| JsValue::from_str("World stop probe尚未准备"))?;
        engine::runtime::world::verify_world_stop(mode, probe)
            .map_err(|error| JsValue::from_str(&error))
    })
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
thread_local! {
    static WATCHDOG_PROBE: RefCell<Option<std::sync::Arc<engine::runtime::watchdog_verification::WatchdogProbe>>> =
        const { RefCell::new(None) };
}

/// 验证专用：首次实际收件前准备共享阶段字，不替代生产 watchdog。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_watchdog_prepare(mode: u32) -> Result<u32, JsValue> {
    WATCHDOG_PROBE.with(|store| {
        let mut store = store.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str("watchdog probe 已准备，必须换独立实例"));
        }
        let probe = std::sync::Arc::new(
            engine::runtime::watchdog_verification::WatchdogProbe::new(mode)
                .map_err(|error| JsValue::from_str(&error))?,
        );
        engine::runtime::watchdog_verification::WatchdogProbe::install_panic_probe(&probe);
        let address = probe.address();
        *store = Some(probe);
        Ok(address)
    })
}

/// 验证专用：执行三种原生产入口中的一种，保留 FIFO 和排空后断连断言。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_watchdog_run(mode: u32) -> Result<String, JsValue> {
    WATCHDOG_PROBE.with(|store| {
        let store = store.borrow();
        let probe = store
            .as_ref()
            .ok_or_else(|| JsValue::from_str("watchdog probe 尚未准备"))?;
        engine::runtime::watchdog_verification::verify_watchdog_recv(mode, probe)
            .map_err(|error| JsValue::from_str(&error))
    })
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
thread_local! {
    static WATCHDOG_WAIT_PROBE: RefCell<Option<std::sync::Arc<engine::runtime::watchdog_wait_verification::WaitProbe>>> =
        const { RefCell::new(None) };
}

/// 验证专用：同一 memory 一次准备实际收件边界 probe，配置仍由调用者显式初始化。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_watchdog_wait_prepare(mode: u32) -> Result<u32, JsValue> {
    WATCHDOG_WAIT_PROBE.with(|store| {
        let mut store = store.borrow_mut();
        if store.is_some() {
            return Err(JsValue::from_str("wait probe 已准备，必须换独立 memory"));
        }
        let probe = std::sync::Arc::new(
            engine::runtime::watchdog_wait_verification::WaitProbe::new(mode)
                .map_err(|error| JsValue::from_str(&error))?,
        );
        let address = probe.address();
        *store = Some(probe);
        Ok(address)
    })
}

/// 验证专用：执行实际相位/Hot/quiet/裸 recv 选路与返回前过滤；不模拟 clock/channel。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_watchdog_wait_boundary(mode: u32) -> Result<String, JsValue> {
    WATCHDOG_WAIT_PROBE.with(|store| {
        let probe = store
            .borrow()
            .as_ref()
            .cloned()
            .ok_or_else(|| JsValue::from_str("wait probe 尚未准备"))?;
        engine::runtime::watchdog_wait_verification::verify_wait_boundary(mode, probe)
            .map_err(|error| JsValue::from_str(&error))
    })
}

/// 句柄内执行闭包；句柄无效 → 抛 JsValue。
fn with_session<T>(
    handle: u32,
    f: impl FnOnce(&mut ProtocolSession) -> Result<T, JsValue>,
) -> Result<T, JsValue> {
    REGISTRY.with(|registry| {
        registry
            .borrow_mut()
            .with_session(handle, f)
            .map_err(|message| JsValue::from_str(&message))?
    })
}

#[cfg(test)]
mod error_layout_tests {
    use super::*;

    #[test]
    fn step_update_error_keeps_fatal_payload_indirect() {
        assert!(std::mem::size_of::<StepUpdateError>() <= 2 * std::mem::size_of::<String>());
    }
}

#[cfg(test)]
mod catalog_boundary_tests {
    use super::*;
    #[test]
    fn catalog_failure_keeps_numeric_company_context() {
        let error = engine::session::CompanyCatalogViewError::UnknownListedStock {
            company: engine::company::CompanyId(7),
        };
        let failure = HostFailure::catalog(
            &error,
            "company_catalog_view",
            "web-wasm.company_catalog_view",
        );
        assert_eq!(
            serde_json::to_value(failure).unwrap()["context"]["fault"],
            serde_json::json!({"code":3019,"context":[7]})
        );
    }
}

#[cfg(test)]
mod runtime_sync_policy_tests;

/// 验证专用：在已绑定的 engine 或 ingress TLS 中触发静态 panic。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_tombstone_primary_panic() {
    panic!("WASM_PRIMARY_TOMBSTONE_PROBE");
}

/// 验证专用：通过实际消费者栏杆度量提交返回与析构完成的不同边界。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_deferred_reclamation() -> Result<String, JsValue> {
    deferred_lifecycle_verification::observe_normal()
        .map(|observation| observation.to_string())
        .map_err(JsValue::from_str)
}

/// 由 engine Worker 在 supervisor 确认 substrate 后启动唯一后台析构消费者。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn start_wasm_reclaimer() -> Result<(), JsValue> {
    libos::deferred_drop::start_wasm_reclaimer()
        .map_err(|error| JsValue::from_str(&error.to_string()))
}

/// 消费 engine 持有的后台析构队列；退出及槽回收仍由 supervisor 独立证明。
#[cfg(target_family = "wasm")]
#[wasm_bindgen]
pub fn close_wasm_reclaimer() -> Result<bool, JsValue> {
    libos::deferred_drop::close_wasm_reclaimer()
        .map_err(|error| JsValue::from_str(&error.to_string()))
}

#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
mod deferred_lifecycle_verification;

/// 验证专用：观察真实 LibOS 析构提交，不让夹具替代产品 owner。
#[cfg(all(target_family = "wasm", feature = "verification-harness"))]
#[wasm_bindgen]
pub fn verification_deferred_lifecycle_contract(stage: &str) -> Result<String, JsValue> {
    deferred_lifecycle_verification::observe(stage)
        .map(|observation| observation.to_string())
        .map_err(JsValue::from_str)
}
