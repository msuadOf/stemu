use super::*;

#[test]
fn matching_pong_clears_only_the_current_ping_deadline() {
    let now = tokio::time::Instant::now();
    let mut heartbeat = WsHeartbeat::default();
    let first = heartbeat.ping(now).unwrap();
    assert_eq!(heartbeat.deadline(), Some(now + Duration::from_secs(10)));
    heartbeat.pong(b"wrong");
    assert!(heartbeat.deadline().is_some());
    heartbeat.pong(&first);
    assert!(heartbeat.deadline().is_none());
    let second = heartbeat.ping(now + Duration::from_secs(30)).unwrap();
    heartbeat.pong(&first);
    assert_eq!(heartbeat.deadline(), Some(now + Duration::from_secs(40)));
    heartbeat.pong(&second);
    assert!(heartbeat.deadline().is_none());
}

#[tokio::test(start_paused = true)]
async fn pong_deadline_cancels_a_connection_blocked_inside_an_await() {
    struct DropMarker(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for DropMarker {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let marker = DropMarker(dropped.clone());
    let connection = async move {
        let _marker = marker;
        std::future::pending::<()>().await;
    };
    let started = tokio::time::Instant::now();
    let (_sender, mut receiver) =
        tokio::sync::watch::channel(Some(started + Duration::from_secs(10)));
    supervise_ws_connection(connection, &mut receiver).await;
    assert_eq!(
        tokio::time::Instant::now() - started,
        Duration::from_secs(10)
    );
    assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn a_pong_arriving_at_the_deadline_cannot_reopen_the_connection() {
    let mut heartbeat = WsHeartbeat::default();
    let payload = heartbeat.ping(tokio::time::Instant::now()).unwrap();
    let deadline = heartbeat.deadline();
    tokio::time::advance(Duration::from_secs(10)).await;
    heartbeat.pong(&payload);
    assert_eq!(heartbeat.deadline(), deadline);
}

#[tokio::test(start_paused = true)]
async fn an_expired_deadline_prevents_connection_poll_from_renewing_it() {
    let polled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = polled.clone();
    let (sender, mut receiver) = tokio::sync::watch::channel(Some(tokio::time::Instant::now()));
    let connection = async move {
        observed.store(true, std::sync::atomic::Ordering::SeqCst);
        sender.send_replace(Some(tokio::time::Instant::now() + Duration::from_secs(30)));
        std::future::pending::<()>().await;
    };
    supervise_ws_connection(connection, &mut receiver).await;
    assert!(!polled.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn an_outstanding_ping_cannot_be_replaced_after_runtime_delay() {
    let mut heartbeat = WsHeartbeat::default();
    heartbeat.ping(tokio::time::Instant::now()).unwrap();
    let deadline = heartbeat.deadline();
    tokio::time::advance(Duration::from_secs(30)).await;
    assert!(heartbeat.ping(tokio::time::Instant::now()).is_none());
    assert_eq!(heartbeat.deadline(), deadline);
}
