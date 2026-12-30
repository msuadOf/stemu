//! 用真实 ArchiveLane 与 SQLite 验证日终候选、失败收据和盘中隔离。
use super::*;

#[path = "../../../../../packages/engine/tests/publications/session_fixture.rs"]
mod fixture;

fn with_archive(game: ProtocolSession) -> (ActorHarness, NativeDatabase) {
    let database = NativeDatabase::open_in_memory().unwrap();
    let mut harness = ActorHarness::new_protocol_actor(
        game,
        false,
        PausePreferences::default(),
        "sqlite",
        "sqlite",
    );
    harness.attach_archive(&database);
    (harness, database)
}

fn weekend() -> ProtocolSession {
    ProtocolSession::new(
        fixture::civil_setup(CivilDate::from_iso("2030-01-05").unwrap()),
        41,
    )
    .unwrap()
}

#[tokio::test]
async fn desktop_successful_closed_day_writes_native_archive_without_client_save() {
    let (mut harness, database) = with_archive(weekend());
    assert!(database.load("current").unwrap().is_none());
    // 首条写回收据可能令 runner 提前让出，逐次越过已提交的两个休市日。
    for _ in 0..2 {
        if !harness.actor.game.civil_day_ready().unwrap() {
            break;
        }
        harness.actor.run_cycle(0);
        harness.flush_archive().await.unwrap();
    }
    let slot = database.load("current").unwrap().unwrap();
    assert_eq!(
        slot.civil_clock.settled_through,
        Some(CivilDate::from_iso("2030-01-06").unwrap())
    );
    assert_eq!(
        serde_json::to_value(&slot).unwrap(),
        serde_json::to_value(harness.actor.game.save().unwrap()).unwrap()
    );
    harness.actor.shutdown_authority().await.unwrap();
}

#[tokio::test]
async fn desktop_failed_write_preserves_archive_and_emits_recoverable_failure() {
    let mut game = weekend();
    let update = game.end_civil_day_update().unwrap();
    let previous = native_store::DayEndCandidate::capture(
        &game,
        &engine::session::protocol::SaveCandidateKey {
            seq: update.seq_to,
            settled_date: update.boundary.settled_date,
        },
    )
    .unwrap();
    let (mut harness, database) = with_archive(game);
    let (writer, _) = harness.actor.archive.as_ref().unwrap();
    writer.save_day_end(&previous).unwrap();
    harness.subscribe_failures();
    database
        .with_connection(|connection| {
            connection.execute_batch("PRAGMA query_only = ON")?;
            Ok(())
        })
        .unwrap();
    harness.actor.run_cycle(0);
    harness.flush_archive().await.unwrap();
    let failure: serde_json::Value =
        serde_json::from_str(&harness.subscribe_failures().try_recv().unwrap()).unwrap();
    assert_eq!(failure["code"], "DAY_END_ARCHIVE_FAILED");
    assert_eq!(failure["recoverable"], true);
    assert!(!harness.actor.pacing.is_running());
    assert!(!harness.actor.cmd_rx.is_closed());
    assert!(harness.actor.archive_order.is_blocked());
    assert_eq!(
        serde_json::to_value(database.load("current").unwrap().unwrap()).unwrap(),
        serde_json::to_value(previous).unwrap()
    );
    assert!(harness.actor.shutdown_authority().await.is_err());
}

#[tokio::test]
async fn desktop_trading_day_only_persists_after_full_close_and_never_reloads_intraday() {
    let mut setup = fixture::civil_setup(CivilDate::from_iso("2030-01-02").unwrap());
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.stocks[0].float_shares = 0;
    let (mut harness, database) = with_archive(ProtocolSession::new(setup, 41).unwrap());
    for _ in 0..fixture::TICKS_PER_DAY - 1 {
        harness.actor.run_cycle(1);
        assert!(database.load("current").unwrap().is_none());
    }
    harness.actor.run_cycle(1);
    harness.flush_archive().await.unwrap();
    let saved = database.load("current").unwrap().unwrap();
    assert_eq!(
        saved.civil_clock.settled_through,
        Some(CivilDate::from_iso("2030-01-02").unwrap())
    );
    assert!(saved.resting_orders.values().all(Vec::is_empty));
    // 统一委托簿后，集合竞价和连续竞价的在途委托都保存在 live_envelopes。
    assert!(saved.runtime_state.live_envelopes.is_empty());
    database
        .with_connection(|connection| {
            connection.execute(
                "UPDATE archive_slots SET payload='corrupt external edit'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    harness.actor.run_cycle(1);
    assert_eq!(harness.actor.game.tick(), fixture::TICKS_PER_DAY + 1);
    assert!(database.load("current").is_err());
    assert_eq!(
        harness.actor.game.save().unwrap().snapshot.tick,
        fixture::TICKS_PER_DAY
    );
    harness.actor.shutdown_authority().await.unwrap();
}
