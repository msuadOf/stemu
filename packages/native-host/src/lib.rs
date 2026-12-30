//! 纯 Rust 原生会话宿主（actor-per-session + SQLite 日终归档 + 公共观察流抽象）。
//!
//! 本 crate 承接桌面端与未来原生客户端（如 Bevy / egui）共享的权威运行态：
//! - 进程内客户端用 [`observer::NativeObserver`] 接收共享的行情帧、席位视图、故障与缺口。
//! - Tauri 等传输端实现 [`HostEventSink`]，继续使用原有的增量和序列化契约。
//! - 每个 `ProtocolSession` 由独立异步 actor 驱动，控制命令经 mpsc + oneshot 交付，
//!   观察流由独立任务投递，不依赖 UI 框架。
//! - **防御式（铁律二）**：所有投递、归档与协议错误均显式返回，绝不静默吞错。

pub mod actor;
pub mod observer;
pub use actor::{MarketStatus, PacingStatus};

use serde::Serialize;
use std::sync::Arc;

/// 零堆分配将 `u64` 序列化为规范十进制 JSON 字符串（保持既有 JS 安全整数线协议契约）。
pub fn serialize_u64_decimal_str<S: serde::Serializer>(
    value: &u64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut buf = [0u8; 20];
    let mut n = *value;
    let mut pos = buf.len();
    if n == 0 {
        pos -= 1;
        buf[pos] = b'0';
    } else {
        while n > 0 {
            pos -= 1;
            buf[pos] = b'0' + (n % 10) as u8;
            n /= 10;
        }
    }
    let text = std::str::from_utf8(&buf[pos..]).expect("ASCII decimal digits");
    serializer.serialize_str(text)
}

/// 公共观察流事件名（供 Tauri IPC 等事件总线适配器保持既有前端监听契约）。
pub const ENGINE_EVENT_NAME: &str = "engine-event";
/// 宿主/引擎故障事件名（供 Tauri IPC 等事件总线适配器保持既有前端监听契约）。
pub const ENGINE_FAILURE_NAME: &str = "engine-failure";

/// 一次权威步进或日界更新的载荷。
#[derive(Debug, Clone, Serialize)]
pub struct EngineEventPayload {
    /// 会话 ID（由 `SessionManager::new_session` 生成；`Arc<str>` 避免每批堆分配）。
    pub session_id: Arc<str>,
    /// 成功读档后更换；用于丢弃另一条通道上晚到的旧时间线事件（`Arc<str>` 避免每批堆分配）。
    pub timeline_id: Arc<str>,
    pub update: engine::session::protocol::EngineUpdate,
}

/// 带发布序号与观察者租约的增量更新（与既有 Tauri IPC 序列化形态逐字节一致，零每批 String 堆分配）。
#[derive(Debug, Clone, Serialize)]
pub struct ObservedUpdate {
    #[serde(serialize_with = "serialize_u64_decimal_str")]
    pub observer_lease: u64,
    #[serde(flatten)]
    pub payload: EngineEventPayload,
    #[serde(serialize_with = "serialize_u64_decimal_str")]
    pub publication_ordinal: u64,
}

/// 观察者缺口游标。
#[derive(Debug, Clone, Serialize)]
pub struct GapCursor {
    pub through: String,
}

/// 观察者缺口通知（与既有 Tauri IPC 序列化形态逐字节一致）。
#[derive(Debug, Clone, Serialize)]
pub struct GapNotice {
    pub session_id: String,
    pub timeline_id: String,
    pub gap: GapCursor,
    pub observer_lease: String,
}

/// 宿主或引擎故障载荷（与既有 Tauri IPC 序列化形态逐字节一致）。
#[derive(Debug, Clone, Serialize)]
pub struct EngineFailurePayload {
    pub session_id: String,
    pub timeline_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publication_ordinal: Option<String>,
    #[serde(flatten)]
    pub failure: actor::HostFailure,
    pub events: [engine::Event; 0],
}

/// 带可选观察者租约的故障事件（与既有 Tauri IPC 序列化形态逐字节一致）。
#[derive(Debug, Clone, Serialize)]
pub struct ObservedFailure {
    #[serde(flatten)]
    pub payload: EngineFailurePayload,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observer_lease: Option<String>,
}

/// 统一格式化会话命令投递失败文案。
pub fn map_send_error(e: actor::SendCommandError) -> String {
    format!("会话指令失败：{e}")
}

impl From<actor::SendCommandError> for String {
    fn from(e: actor::SendCommandError) -> Self {
        map_send_error(e)
    }
}

/// 原生宿主公共观察流输出口：将 `SessionActor` / `Delivery` 与具体宿主壳解耦。
///
/// - Tauri 桌面壳实现此 trait，把 4 类事件通过 `AppHandle::emit` 推给 WebView；
/// - 进程内客户端直接使用 [`observer::NativeObserver`]，无需实现传输接口。
pub trait HostEventSink: Clone + Send + Sync + 'static {
    /// 投递带发布序号与观察者租约的增量更新。
    fn emit_observed_update(&self, event: ObservedUpdate) -> Result<(), String>;
    /// 投递无序号直发更新（仅用于内联同步测试或兼容路径）。
    fn emit_raw_update(&self, event: EngineEventPayload) -> Result<(), String>;
    /// 投递宿主/引擎故障事件。
    fn emit_failure(&self, event: ObservedFailure) -> Result<(), String>;
    /// 投递观察者缺口通知。
    fn emit_gap(&self, event: GapNotice) -> Result<(), String>;
}

type EventListener = std::sync::Arc<dyn Fn(String) + Send + Sync>;

/// 纯内存事件接收器，供无 Tauri 环境的单元测试与原生客户端调试使用。
#[derive(Clone, Default)]
pub struct MemoryEventSink {
    listeners: std::sync::Arc<std::sync::Mutex<Vec<(String, EventListener)>>>,
}

impl MemoryEventSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// 订阅指定事件名，回调接收与 Tauri IPC 完全一致的 JSON 字符串载荷。
    pub fn listen<F>(&self, event_name: impl Into<String>, handler: F)
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        self.listeners
            .lock()
            .expect("MemoryEventSink 监听器锁已中毒")
            .push((event_name.into(), std::sync::Arc::new(handler)));
    }

    fn dispatch<T: Serialize>(&self, event_name: &str, payload: &T) -> Result<(), String> {
        let json = serde_json::to_string(payload)
            .map_err(|error| format!("序列化原生宿主事件 {event_name} 失败：{error}"))?;
        let callbacks: Vec<_> = self
            .listeners
            .lock()
            .expect("MemoryEventSink 监听器锁已中毒")
            .iter()
            .filter(|(name, _)| name == event_name)
            .map(|(_, cb)| std::sync::Arc::clone(cb))
            .collect();
        for cb in callbacks {
            cb(json.clone());
        }
        Ok(())
    }
}

impl HostEventSink for MemoryEventSink {
    fn emit_observed_update(&self, event: ObservedUpdate) -> Result<(), String> {
        self.dispatch(ENGINE_EVENT_NAME, &event)
    }

    fn emit_raw_update(&self, event: EngineEventPayload) -> Result<(), String> {
        self.dispatch(ENGINE_EVENT_NAME, &event)
    }

    fn emit_failure(&self, event: ObservedFailure) -> Result<(), String> {
        self.dispatch(ENGINE_FAILURE_NAME, &event)
    }

    fn emit_gap(&self, event: GapNotice) -> Result<(), String> {
        self.dispatch(ENGINE_EVENT_NAME, &event)
    }
}
