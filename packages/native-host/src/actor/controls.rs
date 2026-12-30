//! 控制的提交与等候可以分开。调用线程决定入队顺序，actor 应用后才返回结果。
use super::{PausePreferences, SendCommandError, SessionCommand, SessionError, SessionHandles};
use libos::native_async::oneshot;

#[must_use = "请通过 wait 或 try_result 检查命令是否被应用"]
pub struct ControlReceipt(oneshot::Receiver<Result<(), SessionError>>);

impl ControlReceipt {
    /// 等到 actor 应用控制或明确拒绝它。丢弃回执不会撤销已经提交的命令。
    pub async fn wait(self) -> Result<(), SendCommandError> {
        self.0
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    /// 在界面线程非阻塞读取一次。None 表示尚未完成，收到结果后应移除此回执。
    pub fn try_result(&mut self) -> Option<Result<(), SendCommandError>> {
        match self.0.try_recv() {
            Ok(result) => {
                Some(result.map_err(|error| SendCommandError::Rejected(error.to_string())))
            }
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => Some(Err(SendCommandError::ActorGone)),
        }
    }
}

impl SessionHandles {
    fn control(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<(), SessionError>>) -> SessionCommand,
    ) -> Result<ControlReceipt, SendCommandError> {
        let (reply, result) = oneshot::channel();
        self.cmd_tx
            .send(command(reply))
            .map_err(|_| SendCommandError::ActorGone)?;
        Ok(ControlReceipt(result))
    }

    /// 暂停时提交一拍。回执只表示操作结果，市场事实由观察流按序交付。
    pub fn request_step(&self, generation: u64) -> Result<ControlReceipt, SendCommandError> {
        self.control(|reply| SessionCommand::StepOnce { generation, reply })
    }

    pub fn request_speed(&self, speed: f64) -> Result<ControlReceipt, SendCommandError> {
        self.control(|reply| SessionCommand::SetSpeed { speed, reply })
    }

    pub fn request_running(&self, running: bool) -> Result<ControlReceipt, SendCommandError> {
        self.control(|reply| SessionCommand::SetRunning { running, reply })
    }

    pub fn request_pause_preferences(
        &self,
        preferences: PausePreferences,
    ) -> Result<ControlReceipt, SendCommandError> {
        self.control(|reply| SessionCommand::SetPausePreferences { preferences, reply })
    }

    pub async fn step_once(&self, generation: u64) -> Result<(), SendCommandError> {
        self.request_step(generation)?.wait().await
    }

    pub async fn set_speed(&self, speed: f64) -> Result<(), SendCommandError> {
        self.request_speed(speed)?.wait().await
    }

    pub async fn set_running(&self, running: bool) -> Result<(), SendCommandError> {
        self.request_running(running)?.wait().await
    }

    pub async fn set_pause_preferences(
        &self,
        preferences: PausePreferences,
    ) -> Result<(), SendCommandError> {
        self.request_pause_preferences(preferences)?.wait().await
    }
}
