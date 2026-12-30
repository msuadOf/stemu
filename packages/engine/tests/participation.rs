//! 参与者只能接纳已提交事实。准备失败不推进下一步，重试不得重新撮合或再次结算。
#![cfg(feature = "verification-harness")]
use engine::session::authority_contract::setup;
use engine::session::protocol::TickFrame;
use engine::{
    Intent, LimitPrice, MarketCommit, MarketParticipant, Money, Side, Simulation, StockId,
};

#[derive(Default)]
struct Ledger {
    fail_tick: Option<u64>,
    fail_civil: bool,
    accepted: Vec<(u64, u64)>,
    days: usize,
}

impl MarketParticipant for Ledger {
    type Prepared = (u64, u64);

    fn finish_batch(&self, _: &TickFrame) -> bool {
        true
    }

    fn prepare(&self, _: &Simulation, change: &MarketCommit) -> Result<Self::Prepared, String> {
        match change {
            MarketCommit::Ticks(batch) => {
                assert_eq!(batch.frames.len(), 1, "决策点不能只提供批末账户");
                let frame = &batch.frames[0];
                assert_eq!(frame.tick, batch.runtime.tick());
                if self.fail_tick == Some(frame.tick) {
                    return Err("持仓校验未通过".into());
                }
                Ok((frame.tick, frame.seq_to))
            }
            MarketCommit::Civil(update) => {
                if self.fail_civil {
                    return Err("日结准备未通过".into());
                }
                Ok((update.tick, update.seq_to))
            }
        }
    }

    fn apply(&mut self, change: MarketCommit, prepared: Self::Prepared) {
        self.days += usize::from(matches!(change, MarketCommit::Civil(_)));
        self.accepted.push(prepared);
    }
}

fn buy() -> Intent {
    Intent::PlaceLimit {
        code: StockId(0),
        side: Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(1000)),
        qty: 100,
    }
}

#[test]
fn a_pending_tick_blocks_ingress_until_only_that_commit_is_retried() {
    let mut market = Simulation::new(setup(), 1).unwrap();
    let mut ledger = Ledger {
        fail_tick: Some(2),
        ..Default::default()
    };
    let input = market.input();
    let receipt = input.submit(buy()).unwrap();
    let error = market.advance_day(&mut ledger).unwrap_err();
    assert!(error.to_string().contains("持仓校验未通过"));
    let committed = market.status();
    assert_eq!(committed.tick, 2);
    assert!(!committed.pacing.running);
    assert!(market.processed_inputs().includes(&receipt));
    assert_eq!(ledger.accepted.len(), 1);
    assert!(market.step(&mut ledger).is_err());
    assert!(market.set_running(true).is_err());
    assert!(input.submit(buy()).is_err());
    assert!(market.retry(&mut ledger).is_err());
    assert_eq!(market.status().seq, committed.seq);
    assert_eq!(ledger.accepted.len(), 1);
    ledger.fail_tick = None;
    assert!(market.retry(&mut ledger).unwrap());
    assert!(!market.retry(&mut ledger).unwrap());
    assert_eq!(ledger.accepted[1], (committed.tick, committed.seq));
    assert_eq!(market.baseline().unwrap().working_orders.len(), 1);
    input.submit(buy()).unwrap();
    market.advance_day(&mut ledger).unwrap();
    assert_eq!(
        ledger.accepted.iter().map(|x| x.0).collect::<Vec<_>>(),
        [1, 2, 3, 4, 4]
    );
    assert_eq!(ledger.days, 1);
    market.shutdown().unwrap();
}

#[test]
fn a_failed_civil_participant_can_resume_without_recreating_the_save() {
    let mut market = Simulation::new(setup(), 3).unwrap();
    let mut ledger = Ledger {
        fail_civil: true,
        ..Default::default()
    };
    market.set_speed(f64::INFINITY).unwrap();
    market.set_running(true).unwrap();
    for _ in 0..4 {
        if let Err(err) = market.drive(&mut ledger) {
            assert!(err.to_string().contains("日结准备未通过"));
            break;
        }
    }
    assert_eq!(ledger.days, 0);
    let status = market.status();
    assert_eq!(status.day, 1);
    assert!(!status.pacing.running);
    let key = market.baseline().unwrap().latest_checkpoint.unwrap();
    let slot = market.save_candidate(&key).unwrap();
    assert!(market.advance_day(&mut ledger).is_err());
    ledger.fail_civil = false;
    assert!(market.retry(&mut ledger).unwrap());
    assert_eq!(ledger.days, 1);
    assert_eq!(market.status().seq, status.seq);
    assert!(std::sync::Arc::ptr_eq(
        &slot,
        &market.save_candidate(&key).unwrap()
    ));
    assert!(!market.retry(&mut ledger).unwrap());
    market.shutdown().unwrap();
}

#[test]
fn restoring_a_complete_world_discards_only_the_retired_pending_work() {
    let mut market = Simulation::new(setup(), 3).unwrap();
    market.advance_day(&mut |_| {}).unwrap();
    let key = market.baseline().unwrap().latest_checkpoint.unwrap();
    let slot = market.save_candidate(&key).unwrap();
    let old = market.input();
    let mut ledger = Ledger {
        fail_tick: Some(5),
        ..Default::default()
    };
    assert!(market.step(&mut ledger).is_err());
    let mut bad = slot.as_ref().clone();
    bad.snapshot.tick += 1;
    assert!(market.restore(bad).is_err());
    assert!(market.retry(&mut ledger).is_err());
    market.restore((*slot).clone()).unwrap();
    assert!(!market.retry(&mut ledger).unwrap());
    assert!(old.submit(buy()).is_err());
    market.input().submit(buy()).unwrap();
    assert!(ledger.accepted.is_empty());
    market.shutdown().unwrap();
}
