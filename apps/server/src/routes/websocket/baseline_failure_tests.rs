use super::baseline_wire_messages;
use crate::actor::{HostFailure, PublicBaseline, PublicBaselineSnapshot};

#[test]
fn latched_failure_is_sent_without_installing_a_healthy_wire_baseline() {
    let messages = baseline_wire_messages(PublicBaseline {
        stock_catalog: Vec::new(),
        company_catalog: Vec::new(),
        timeline_generation: 3,
        intraday: Vec::new(),
        snapshot: PublicBaselineSnapshot {
            seq: 4,
            tick: 5,
            day: 1,
            phase: engine::TradingPhase::Continuous,
            mirror_origin: engine::RuntimeMirrorOrigin {
                authority_epoch: 1,
                install_sequence: 4,
                source_tick: 5,
                source_generation: 0,
                day_end_stage: engine::RuntimeMirrorDayEndStage::Tick,
                non_tick_revision: 0,
                mirror_phase: engine::TradingPhase::Continuous,
            },
            markets: Default::default(),
            accounts: Default::default(),
            daily_candles: Default::default(),
            active_daily_candles: Default::default(),
        },
        civil_date: "2030-01-02".into(),
        public_revision: 6,
        public_report_ids: Vec::new(),
        failure: Some(HostFailure::step(
            &engine::session::StepFatal::InvariantViolation {
                location: "server.step".into(),
                description: "receipt chain broke".into(),
            },
        )),
    })
    .unwrap();

    assert_eq!(
        messages.len(),
        1,
        "terminal baseline 不得先作为健康 wire baseline 交付"
    );
    let failure: serde_json::Value = serde_json::from_str(&messages[0]).unwrap();
    assert!(failure.get("Baseline").is_none());
    assert_eq!(failure["HostFailure"]["code"], "STEP_FATAL");
    assert!(failure["HostFailure"]["message"]
        .as_str()
        .unwrap()
        .starts_with("引擎不变量校验失败："));
}
