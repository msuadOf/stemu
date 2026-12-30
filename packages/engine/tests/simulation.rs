//! 外部调用者只依赖引擎公开的受限本席查询、输入和调度。无需异步运行时。
#![cfg(feature = "verification-harness")]

use engine::session::{
    authority::{Authority, PacingStatus},
    protocol::PausePreferences,
    runner::{RequestedSpeed, BASE_TICK_MS},
};
use std::time::{Duration, Instant};

#[test]
fn public_pacing_uses_the_current_authority_sample_and_pause_preferences() {
    let now = Instant::now();
    let mut clock = Authority::new(BASE_TICK_MS, 12, now);
    let pause = PausePreferences {
        pause_after_close: true,
        pause_before_open: false,
    };
    clock.control_speed(2.0, 12, now, None).unwrap();
    clock.control_running(true, 12, now, None).unwrap();
    let status: PacingStatus = clock.pacing_status(14, pause, now + Duration::from_secs(1));
    assert!(status.running && status.speed_metrics.running);
    assert_eq!(status.pause_preferences, pause);
    assert_eq!(
        status.speed_metrics.requested,
        RequestedSpeed::Fixed { multiplier: 2.0 }
    );
    assert_eq!(status.speed_metrics.sample_ticks, 2);
    assert_eq!(status.speed_metrics.sample_duration_ms, 1000);
}
