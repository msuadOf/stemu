//! 桌面会话的创建、注册与清理。启动菜单在会话建立前独立读取 SQLite。
use super::{
    AckRoute, ArchiveAuthority, Delivery, DesktopPacing, HostEventSink, SessionActor,
    SessionCommand, SessionHandles, BASE_TICK_MS,
};
use engine::{
    session::protocol::{PausePreferences, ProtocolSession},
    SaveSlot, SessionError, SessionSetup,
};
use libos::native_async::{self, mpsc, Mutex as AsyncMutex};
use native_store::{
    archive_lane::ArchiveLane, ArchiveSelection, ArchiveWriter, NativeDatabase, StoreError,
};
use std::sync::{Arc, RwLock};

/// 会话注册表只在命令入口短暂加锁，市场推进不访问此处。
#[derive(Clone)]
pub struct SessionManager {
    sessions: Arc<AsyncMutex<std::collections::HashMap<String, Arc<SessionHandles>>>>,
    archive_database: Arc<std::sync::OnceLock<NativeDatabase>>,
    base_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopSessionInitError {
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error("无法启动桌面存档：{0}")]
    Archive(#[from] StoreError),
}

pub(super) fn load_selected_archive(
    database: &NativeDatabase,
) -> Result<Option<SaveSlot>, StoreError> {
    match database.selection()? {
        ArchiveSelection::Selected(slot) => database
            .load(&slot)?
            .map(Some)
            .ok_or_else(|| StoreError::Invalid(format!("桌面当前存档槽 {slot} 不存在"))),
        ArchiveSelection::Uninitialized | ArchiveSelection::Cleared => Ok(None),
    }
}

impl SessionManager {
    /// 默认基准（`BASE_TICK_MS`）。
    pub fn default_base() -> Self {
        Self {
            sessions: Arc::new(AsyncMutex::new(std::collections::HashMap::new())),
            archive_database: Arc::new(std::sync::OnceLock::new()),
            base_ms: BASE_TICK_MS,
        }
    }

    pub fn initialize_archive(&self, database: NativeDatabase) -> Result<(), StoreError> {
        self.archive_database
            .set(database)
            .map_err(|_| StoreError::Invalid("桌面存档数据库重复初始化".into()))
    }

    async fn with_startup_archive<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&NativeDatabase) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let database = self
            .archive_database
            .get()
            .cloned()
            .ok_or_else(|| StoreError::Invalid("桌面存档数据库未初始化".into()))?;
        native_async::spawn_blocking(move || operation(&database))
            .await
            .map_err(|error| StoreError::Invalid(format!("启动存档任务异常退出：{error}")))?
    }

    pub async fn read_startup_archive(&self) -> Result<Option<SaveSlot>, StoreError> {
        self.with_startup_archive(load_selected_archive).await
    }

    pub async fn has_startup_archive(&self) -> Result<bool, StoreError> {
        self.with_startup_archive(|database| {
            Ok(matches!(
                database.selection()?,
                ArchiveSelection::Selected(_)
            ))
        })
        .await
    }

    pub async fn delete_startup_archive(&self) -> Result<(), StoreError> {
        self.with_startup_archive(|database| {
            if let ArchiveSelection::Selected(slot) = database.selection()? {
                database.delete(&slot)?;
            }
            Ok(())
        })
        .await
    }

    pub(super) fn archive_lane(cmd_tx: &mpsc::UnboundedSender<SessionCommand>) -> ArchiveLane {
        let completion = cmd_tx.downgrade();
        ArchiveLane::spawn(move |key, result| {
            if let Err(error) = &result {
                eprintln!(
                    "桌面异步日终归档失败 gen={} seq={}: {error}",
                    key.generation, key.seq
                );
            }
            if let Some(completion) = completion.upgrade() {
                let _ = completion.send(SessionCommand::ArchiveWriteCompleted { key, result });
            }
        })
    }

    /// 创建新 session：构造 `GameSession` → 建 mpsc → spawn actor task → 注册。
    ///
    /// 失败显式返回 `SessionError`（构造非法参数），绝不静默吞（铁律二）。
    /// `sink` 传入供 actor 投递观察流事件给宿主。
    pub async fn new_session<S: HostEventSink>(
        &self,
        setup: SessionSetup,
        seed: u64,
        sink: S,
    ) -> Result<String, DesktopSessionInitError> {
        let game = ProtocolSession::new(setup, seed)?;
        let archive = if let Some(database) = self.archive_database.get().cloned() {
            // writer 租约的互斥可能被上个会话的事务持有，不阻塞 Tokio executor。
            let writer_db = database.clone();
            let writer =
                native_async::spawn_blocking(move || ArchiveWriter::activate(writer_db, "current"))
                    .await
                    .map_err(|error| {
                        StoreError::Invalid(format!("桌面存档租约任务异常退出：{error}"))
                    })??;
            Some((writer, database))
        } else {
            None
        };
        let session_id = uuid::Uuid::new_v4().to_string();

        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let shutdown_result = Arc::new(std::sync::Mutex::new(None));
        let ingress = Arc::new(RwLock::new((1, game.shared_ingress())));
        let ack_route = AckRoute::default();
        let archive_lane = archive.as_ref().map(|_| Self::archive_lane(&cmd_tx));
        let handles = Arc::new(SessionHandles {
            shutdown_result: Arc::clone(&shutdown_result),
            cmd_tx,
            ingress: Arc::clone(&ingress),
            ack_route: ack_route.clone(),
        });

        // 异步锁：Tauri command 在 Tokio runtime 内调用，禁止 blocking_lock 导致 panic。
        self.sessions
            .lock()
            .await
            .insert(session_id.clone(), handles.clone());

        let session_id_shared: Arc<str> = Arc::from(session_id.as_str());
        let actor = SessionActor {
            shutdown_result: Arc::clone(&shutdown_result),
            #[cfg(feature = "host-parity")]
            contract_catalog_failure: false,
            ingress,
            #[cfg(test)]
            injected_step_failure: None,
            pacing: DesktopPacing::new(self.base_ms, game.tick(), native_async::now()),
            game,
            cmd_rx,
            session_id: Arc::clone(&session_id_shared),
            delivery: Delivery::start(sink, session_id.clone(), session_id.clone(), ack_route),
            timeline_id: session_id_shared,
            generation: 1,
            pause_preferences: PausePreferences::default(),
            archive,
            archive_lane,
            archive_order: ArchiveAuthority::new(1, 1),
            archive_epoch: 1,
        };
        native_async::spawn(actor.run());
        Ok(session_id)
    }

    /// 查询 session 句柄（克隆 `Arc<SessionHandles>`）。未知返回 `None`（不静默）。
    pub async fn lookup(&self, session_id: &str) -> Option<Arc<SessionHandles>> {
        self.sessions.lock().await.get(session_id).map(Arc::clone)
    }

    /// 从注册表移除会话并返回最后一个管理句柄，供 shutdown 命令结束 actor。
    pub async fn remove(&self, session_id: &str) -> Option<Arc<SessionHandles>> {
        self.sessions.lock().await.remove(session_id)
    }
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::default_base()
    }
}
