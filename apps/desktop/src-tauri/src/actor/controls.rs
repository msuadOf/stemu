//! 控制命令按邮箱顺序生效，收到 actor 回执后才完成 Tauri 调用。
use super::{PausePreferences, SendCommandError, SessionCommand, SessionError, SessionHandles};
use libos::native_async::oneshot;

impl SessionHandles {
    async fn control(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<(), SessionError>>) -> SessionCommand,
    ) -> Result<(), SendCommandError> {
        let (reply, result) = oneshot::channel();
        self.cmd_tx
            .send(command(reply))
            .map_err(|_| SendCommandError::ActorGone)?;
        result
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn set_speed(&self, speed: f64) -> Result<(), SendCommandError> {
        self.control(|reply| SessionCommand::SetSpeed { speed, reply })
            .await
    }

    pub async fn set_running(&self, running: bool) -> Result<(), SendCommandError> {
        self.control(|reply| SessionCommand::SetRunning { running, reply })
            .await
    }

    pub async fn set_pause_preferences(
        &self,
        preferences: PausePreferences,
    ) -> Result<(), SendCommandError> {
        self.control(|reply| SessionCommand::SetPausePreferences { preferences, reply })
            .await
    }
}
