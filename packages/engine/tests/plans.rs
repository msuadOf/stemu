//! 可跨日的个人交易计划状态机集成测试。
//!
//! 金样覆盖：无变化观察保持方向与真实成交、正向/反向（跨门槛）修订、暂停/恢复、
//! 各终止原因、真实完成、跨日存档往返、日终仅结束子单生命周期。
//! 失败路径覆盖：超目标成交、低于已成交的修订缺理由、反向未跨门槛、过期复活、
//! 接受当成交、未知 PlanId、重复活跃计划、时间回拨、超有效期、非法开户字段。

use std::collections::BTreeMap;

use engine::plans::{OwnerSequence, PlanBook, PlanEvent, PlanOpen};
use engine::{
    AccountId, OpinionSource, OrderId, PauseReason, PlanError, PlanId, PlanOpinion, PlanPolicy,
    PlanRevision, PlanStatus, PlanTarget, ResumeReason, RevisionReason, Side, StockId,
    TerminationReason, TradingPlan, Urgency,
};

fn buy_open() -> PlanOpen {
    PlanOpen {
        account: AccountId(7),
        code: StockId(0),
        direction: Side::Buy,
        target: PlanTarget::ShareCount(1000),
        opinion: PlanOpinion {
            signal_score_bp: 2500,
            source: OpinionSource::Fundamental,
        },
        confidence_bp: 6000,
        urgency: Urgency::Normal,
        horizon_trading_days: 20,
        created_trading_day: 0,
    }
}

fn sell_open(code: StockId) -> PlanOpen {
    PlanOpen {
        account: AccountId(9),
        code,
        direction: Side::Sell,
        target: PlanTarget::ShareCount(800),
        opinion: PlanOpinion {
            signal_score_bp: -2600,
            source: OpinionSource::Technical,
        },
        confidence_bp: 5000,
        urgency: Urgency::Patient,
        horizon_trading_days: 5,
        created_trading_day: 0,
    }
}

struct PlanScenario {
    book: PlanBook,
    id: PlanId,
}

impl PlanScenario {
    fn new_buy() -> Self {
        Self::from_open(buy_open())
    }

    fn from_open(open: PlanOpen) -> Self {
        let mut book = PlanBook::default();
        let id = book.create(open).expect("open plan");
        Self { book, id }
    }

    fn plan(&self) -> &TradingPlan {
        self.book.plan(self.id).expect("scenario plan exists")
    }

    fn accept_and_fill(
        &mut self,
        order_id: OrderId,
        qty: u64,
        trading_day: u64,
        child_complete: bool,
    ) {
        self.book
            .apply(
                self.id,
                PlanEvent::ChildOrderAccepted {
                    order_id,
                    trading_day,
                },
            )
            .expect("accept child order");
        self.book
            .apply(
                self.id,
                PlanEvent::ChildOrderFilled {
                    order_id,
                    qty,
                    child_complete,
                    trading_day,
                },
            )
            .expect("record real fill");
    }
}

fn forward_revision(target: u64, trading_day: u64) -> PlanRevision {
    PlanRevision {
        reason: RevisionReason::SignalShift,
        trading_day,
        direction: Side::Buy,
        target: PlanTarget::ShareCount(target),
        opinion: PlanOpinion {
            signal_score_bp: 3600,
            source: OpinionSource::Fundamental,
        },
        confidence_bp: 6500,
        urgency: Urgency::Normal,
        below_filled_rationale: None,
    }
}

// ---------------------------------------------------------------------------
// 金样：continue / revise / pause / resume / terminate / 真实完成 / 跨日
// ---------------------------------------------------------------------------

/// 信息/风险/约束无变化时，连续观察保持方向、目标与累计真实成交，
/// 不在每观察时重抽买卖，也不推进版本。
#[test]
fn no_change_observations_keep_direction_and_filled_progress() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 400, 0, true);

    for day in 1..=3u64 {
        scenario
            .book
            .apply(
                scenario.id,
                PlanEvent::ObservedNoChange { trading_day: day },
            )
            .expect("calm observation is always applicable");
    }

    let plan = scenario.plan();
    assert_eq!(plan.direction(), Side::Buy);
    assert_eq!(plan.target(), PlanTarget::ShareCount(1000));
    assert_eq!(plan.filled_qty(), 400);
    assert_eq!(plan.status(), PlanStatus::Active);
    assert_eq!(plan.version(), 1);
    assert_eq!(plan.last_revision(), None);
}

/// 同向修订只更新目标与观点，版本 +1 并记录原因；已成交进度保持。
#[test]
fn forward_revision_raises_target_with_version_and_reason() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 400, 0, true);

    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Revised {
                revision: forward_revision(1600, 1),
            },
        )
        .expect("forward revision applies");

    let plan = scenario.plan();
    assert_eq!(plan.target(), PlanTarget::ShareCount(1600));
    assert_eq!(
        plan.filled_qty(),
        400,
        "forward revision must keep real fills"
    );
    assert_eq!(plan.version(), 2);
    assert_eq!(
        plan.last_revision().as_ref().map(|r| r.reason),
        Some(RevisionReason::SignalShift)
    );
    assert_eq!(plan.opinion().signal_score_bp, 3600);
    assert_eq!(plan.review().last_review_signal_score_bp, 3600);
    assert_eq!(plan.status(), PlanStatus::Active);
}

/// 方向迟滞：反向修订必须越过另一侧门槛（默认 ±2000bp）。跨过则翻转方向、
/// 以新方向重新累计成交进度；旧方向的真实成交仍在账户里，不在此重复记账。
#[test]
fn reverse_revision_crossing_opposite_threshold_flips_direction_and_restarts_leg_progress() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 400, 0, true);

    let revision = PlanRevision {
        reason: RevisionReason::SignalShift,
        trading_day: 2,
        direction: Side::Sell,
        target: PlanTarget::ShareCount(1200),
        opinion: PlanOpinion {
            signal_score_bp: -2500,
            source: OpinionSource::Blended,
        },
        confidence_bp: 5500,
        urgency: Urgency::Urgent,
        below_filled_rationale: None,
    };
    scenario
        .book
        .apply(scenario.id, PlanEvent::Revised { revision })
        .expect("reverse revision crossing -2000bp applies");

    let plan = scenario.plan();
    assert_eq!(plan.direction(), Side::Sell);
    assert_eq!(plan.target(), PlanTarget::ShareCount(1200));
    assert_eq!(plan.filled_qty(), 0, "new leg progress starts at zero");
    assert_eq!(plan.urgency(), Urgency::Urgent);
    assert_eq!(plan.version(), 2);
    assert_eq!(plan.status(), PlanStatus::Active);
    assert_eq!(
        plan.active_child_order_id(),
        None,
        "reverse revision drops the old child"
    );
}

/// 修订目标恰好等于已成交时，剩余工作为零：这是真实完成，标 Completed。
#[test]
fn revision_to_exactly_filled_completes_the_plan() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 400, 0, true);

    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Revised {
                revision: forward_revision(400, 1),
            },
        )
        .expect("revision to exactly filled applies");

    let plan = scenario.plan();
    assert_eq!(plan.status(), PlanStatus::Completed);
    assert_eq!(plan.filled_qty(), 400);
}

/// 暂停与恢复都要求显式原因；恢复后可继续成交。
#[test]
fn pause_and_resume_record_explicit_reasons() {
    let mut scenario = PlanScenario::new_buy();

    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Paused {
                reason: PauseReason::IntradayDropAcceleration,
                trading_day: 0,
            },
        )
        .expect("pause with reason");
    assert_eq!(
        scenario.plan().status(),
        PlanStatus::Paused {
            reason: PauseReason::IntradayDropAcceleration,
        }
    );

    // 暂停期间子单仍可能真实成交（现实不可拒绝），但计划不会因此复活报价。
    scenario.accept_and_fill(OrderId(100), 300, 0, true);
    assert_eq!(scenario.plan().filled_qty(), 300);

    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Resumed {
                reason: ResumeReason::TriggerCleared,
                trading_day: 1,
            },
        )
        .expect("resume with reason");
    let plan = scenario.plan();
    assert_eq!(plan.status(), PlanStatus::Active);
    assert_eq!(plan.last_resume(), Some(ResumeReason::TriggerCleared));
}

/// 有效期届满：覆盖最后一个有效交易日的日终将计划以 HorizonExpired 终止；
/// 中途日终不终止。
#[test]
fn horizon_expiry_at_day_end_terminates_with_explicit_reason() {
    let mut book = PlanBook::default();
    let id = book
        .create(PlanOpen {
            horizon_trading_days: 5,
            ..buy_open()
        })
        .expect("open plan");

    book.apply(id, PlanEvent::TradingDayEnded { trading_day: 3 })
        .expect("mid-horizon day end");
    assert_eq!(book.plan(id).unwrap().status(), PlanStatus::Active);

    book.apply(id, PlanEvent::TradingDayEnded { trading_day: 4 })
        .expect("day end of the last valid day");
    assert_eq!(
        book.plan(id).unwrap().status(),
        PlanStatus::Terminated {
            reason: TerminationReason::HorizonExpired,
        }
    );
}

/// 无资金与主动撤销都以 Terminated + 具体原因落地，绝不冒充 Completed。
#[test]
fn funds_unavailable_and_cancelled_terminate_with_explicit_reasons() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 400, 0, true);

    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Terminated {
                reason: TerminationReason::FundsUnavailable,
                trading_day: 2,
            },
        )
        .expect("terminate for funds");
    assert_eq!(
        scenario.plan().status(),
        PlanStatus::Terminated {
            reason: TerminationReason::FundsUnavailable,
        }
    );

    let mut cancelled_scenario = PlanScenario::new_buy();
    cancelled_scenario
        .book
        .apply(
            cancelled_scenario.id,
            PlanEvent::Terminated {
                reason: TerminationReason::Cancelled,
                trading_day: 1,
            },
        )
        .expect("terminate by cancel");
    assert_eq!(
        cancelled_scenario.plan().status(),
        PlanStatus::Terminated {
            reason: TerminationReason::Cancelled,
        }
    );
    assert_eq!(cancelled_scenario.plan().filled_qty(), 0);
}

/// 真实完成：累计真实成交到达目标才标 Completed；委托被接受绝不推进。
#[test]
fn real_fills_reaching_share_target_complete_the_plan() {
    let mut scenario = PlanScenario::from_open(PlanOpen {
        target: PlanTarget::ShareCount(600),
        ..buy_open()
    });

    scenario.accept_and_fill(OrderId(100), 200, 0, true);
    assert_eq!(scenario.plan().status(), PlanStatus::Active);
    // 旧子单生命周期结束后换下一张子单继续执行。
    scenario.accept_and_fill(OrderId(101), 400, 1, true);

    let plan = scenario.plan();
    assert_eq!(plan.filled_qty(), 600);
    assert_eq!(plan.status(), PlanStatus::Completed);
}

/// 日终只结束子单生命周期：清除子单引用，但计划保持原状态、方向与成交进度，
/// 绝不把个人计划标 Completed。
#[test]
fn day_end_ends_only_child_order_lifecycle_not_the_plan() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 400, 0, true);

    scenario
        .book
        .apply(scenario.id, PlanEvent::TradingDayEnded { trading_day: 0 })
        .expect("day end");

    let plan = scenario.plan();
    assert_eq!(
        plan.active_child_order_id(),
        None,
        "child order link ends at day end"
    );
    assert_eq!(plan.status(), PlanStatus::Active);
    assert_eq!(plan.direction(), Side::Buy);
    assert_eq!(plan.filled_qty(), 400);
    assert_eq!(plan.target(), PlanTarget::ShareCount(1000));
}

/// 跨日状态持久化：序列化往返后状态逐字段一致，且后续转移语义完全相同。
#[test]
fn cross_day_state_persists_through_serde_round_trip() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 400, 0, true);
    let PlanScenario { mut book, id } = scenario;
    let sell_id = book.create(sell_open(StockId(1))).expect("open sell plan");
    book.apply(
        sell_id,
        PlanEvent::Paused {
            reason: PauseReason::RiskPressure,
            trading_day: 0,
        },
    )
    .expect("pause sell plan");

    let bytes = serde_json::to_vec(&book).expect("serialize plan book");
    let restored: PlanBook = serde_json::from_slice(&bytes).expect("deserialize plan book");
    assert_eq!(restored, book, "round trip must preserve every field");

    // 恢复后的书对同一后续事件产生同一结果（跨日语义不漂移）。
    let mut restored = restored;
    let status = restored
        .apply(
            id,
            PlanEvent::ChildOrderAccepted {
                order_id: OrderId(200),
                trading_day: 1,
            },
        )
        .expect("post-restore acceptance");
    book.apply(
        id,
        PlanEvent::ChildOrderAccepted {
            order_id: OrderId(200),
            trading_day: 1,
        },
    )
    .expect("original acceptance");
    assert_eq!(status, book.plan(id).unwrap().status());
    assert_eq!(restored, book);

    // 未知字段拒绝：存档校验不静默吞掉多余字段。
    let mut value = serde_json::to_value(book.plan(id).unwrap()).unwrap();
    value
        .as_object_mut()
        .expect("plan serializes to an object")
        .insert("mystery_field".into(), serde_json::Value::Bool(true));
    serde_json::from_value::<TradingPlan>(value).expect_err("unknown fields must be rejected");
}

/// 超目标真实成交（零股卖出等）：真实成交如实入账，但计划必须以显式原因终止。
#[test]
fn excess_real_fill_is_recorded_honestly_and_terminates_with_reason() {
    let mut scenario = PlanScenario::from_open(PlanOpen {
        target: PlanTarget::ShareCount(500),
        ..buy_open()
    });
    scenario.accept_and_fill(OrderId(100), 400, 0, false);

    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::ChildOrderExcessFilled {
                order_id: OrderId(100),
                qty: 200,
                trading_day: 0,
            },
        )
        .expect("excess fill with explicit handling");

    let plan = scenario.plan();
    assert_eq!(plan.filled_qty(), 600, "real fill is recorded honestly");
    assert_eq!(
        plan.status(),
        PlanStatus::Terminated {
            reason: TerminationReason::FilledBeyondTarget,
        }
    );
}

/// 修订目标低于已成交且携带终止理由：目标如实下调，计划以该理由终止。
#[test]
fn revision_below_filled_with_rationale_applies_and_terminates() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 600, 0, true);

    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Revised {
                revision: PlanRevision {
                    reason: RevisionReason::RiskTriggered,
                    trading_day: 1,
                    direction: Side::Buy,
                    target: PlanTarget::ShareCount(400),
                    opinion: PlanOpinion {
                        signal_score_bp: 2100,
                        source: OpinionSource::Fundamental,
                    },
                    confidence_bp: 3000,
                    urgency: Urgency::Normal,
                    below_filled_rationale: Some(TerminationReason::FundsUnavailable),
                },
            },
        )
        .expect("below-filled revision with rationale");

    let plan = scenario.plan();
    assert_eq!(plan.target(), PlanTarget::ShareCount(400));
    assert_eq!(plan.version(), 2);
    assert_eq!(
        plan.status(),
        PlanStatus::Terminated {
            reason: TerminationReason::FundsUnavailable,
        }
    );
}

/// 计划终止后同一账户+股票可开新计划；PlanId 不复用、单调递增，旧计划仍可追溯。
#[test]
fn terminated_plan_slot_allows_a_new_plan_with_a_new_stable_plan_id() {
    let mut scenario = PlanScenario::new_buy();
    let first_id = scenario.id;
    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Terminated {
                reason: TerminationReason::Cancelled,
                trading_day: 0,
            },
        )
        .expect("terminate first plan");
    assert!(
        scenario
            .book
            .active_investor_plan(AccountId(7), &StockId(0))
            .is_none(),
        "terminated plan is not the active plan"
    );

    let second_id = scenario
        .book
        .create(buy_open())
        .expect("re-open after termination");
    assert_ne!(second_id, first_id, "plan ids are never reused");
    assert_eq!(
        second_id,
        PlanId {
            owner: AccountId(7),
            sequence: 1
        }
    );
    assert_eq!(
        scenario.book.plan(first_id).unwrap().status(),
        PlanStatus::Terminated {
            reason: TerminationReason::Cancelled,
        }
    );
    assert_eq!(
        scenario
            .book
            .active_investor_plan(AccountId(7), &StockId(0))
            .map(|p| p.plan_id()),
        Some(second_id)
    );

    // 新计划活跃期间，同一账户+股票再开计划仍被拒绝。
    assert!(matches!(
        scenario.book.create(buy_open()).unwrap_err(),
        PlanError::DuplicateActivePlan { .. }
    ));
}

// ---------------------------------------------------------------------------
// 失败路径：全部为类型化拒绝，不静默 fallback
// ---------------------------------------------------------------------------

#[test]
fn fill_beyond_target_is_rejected() {
    let mut scenario = PlanScenario::from_open(PlanOpen {
        target: PlanTarget::ShareCount(500),
        ..buy_open()
    });
    scenario.accept_and_fill(OrderId(100), 400, 0, false);

    let err = scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::ChildOrderFilled {
                order_id: OrderId(100),
                qty: 200,
                child_complete: false,
                trading_day: 0,
            },
        )
        .expect_err("fill beyond target must be rejected");
    assert!(matches!(err, PlanError::FillExceedsTarget { .. }));

    let plan = scenario.plan();
    assert_eq!(
        plan.filled_qty(),
        400,
        "rejected fill leaves state unchanged"
    );
    assert_eq!(plan.status(), PlanStatus::Active);
}

#[test]
fn revision_below_filled_without_termination_rationale_is_rejected() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 600, 0, true);

    let err = scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Revised {
                revision: forward_revision(400, 1),
            },
        )
        .expect_err("below-filled revision without rationale must be rejected");
    assert!(matches!(
        err,
        PlanError::RevisionBelowFilledRequiresRationale { .. }
    ));
    let plan = scenario.plan();
    assert_eq!(plan.version(), 1, "rejected revision does not bump version");
    assert_eq!(plan.target(), PlanTarget::ShareCount(1000));
}

#[test]
fn reverse_revision_below_opposite_threshold_is_rejected() {
    let mut scenario = PlanScenario::new_buy();

    let err = scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Revised {
                revision: PlanRevision {
                    reason: RevisionReason::SignalShift,
                    trading_day: 1,
                    direction: Side::Sell,
                    target: PlanTarget::ShareCount(1200),
                    opinion: PlanOpinion {
                        signal_score_bp: -1500,
                        source: OpinionSource::Blended,
                    },
                    confidence_bp: 5500,
                    urgency: Urgency::Normal,
                    below_filled_rationale: None,
                },
            },
        )
        .expect_err("reverse without crossing -2000bp must be rejected");
    assert!(matches!(
        err,
        PlanError::ReverseRevisionBelowThreshold { .. }
    ));
    let plan = scenario.plan();
    assert_eq!(plan.direction(), Side::Buy, "direction is not flipped");
    assert_eq!(plan.version(), 1);
}

/// 重复相同输入的修订（方向/目标/紧迫度/信心/观点全一致）被拒绝：不在零附近翻单。
#[test]
fn unchanged_revision_is_rejected() {
    let mut scenario = PlanScenario::new_buy();

    let err = scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::Revised {
                revision: PlanRevision {
                    reason: RevisionReason::SignalShift,
                    trading_day: 1,
                    direction: Side::Buy,
                    target: PlanTarget::ShareCount(1000),
                    opinion: PlanOpinion {
                        signal_score_bp: 2500,
                        source: OpinionSource::Fundamental,
                    },
                    confidence_bp: 6000,
                    urgency: Urgency::Normal,
                    below_filled_rationale: None,
                },
            },
        )
        .expect_err("identical revision is a no-op and must be rejected");
    assert!(matches!(err, PlanError::UnchangedRevision { .. }));
}

#[test]
fn expired_plan_cannot_revive() {
    let mut scenario = PlanScenario::from_open(PlanOpen {
        horizon_trading_days: 5,
        ..buy_open()
    });
    scenario
        .book
        .apply(scenario.id, PlanEvent::TradingDayEnded { trading_day: 4 })
        .expect("horizon expires at day end");

    for event in [
        PlanEvent::ObservedNoChange { trading_day: 5 },
        PlanEvent::Resumed {
            reason: ResumeReason::TriggerCleared,
            trading_day: 5,
        },
        PlanEvent::Revised {
            revision: forward_revision(2000, 5),
        },
        PlanEvent::ChildOrderAccepted {
            order_id: OrderId(300),
            trading_day: 5,
        },
    ] {
        let err = scenario
            .book
            .apply(scenario.id, event)
            .expect_err("terminal plan rejects every event");
        assert!(
            matches!(err, PlanError::InvalidTransition { .. }),
            "expected InvalidTransition, got {err:?}"
        );
    }
    // 显式到期事件只接受真正越过有效期末日的调用；提前调用同样拒绝。
    let mut early_expiry_scenario = PlanScenario::new_buy();
    let err = early_expiry_scenario
        .book
        .apply(
            early_expiry_scenario.id,
            PlanEvent::Expired { trading_day: 0 },
        )
        .expect_err("expire before horizon end is rejected");
    assert!(matches!(err, PlanError::ExpireBeforeHorizonEnd { .. }));
}

#[test]
fn order_acceptance_never_advances_fill_and_bogus_fills_are_rejected() {
    let mut scenario = PlanScenario::new_buy();

    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::ChildOrderAccepted {
                order_id: OrderId(100),
                trading_day: 0,
            },
        )
        .expect("acceptance");
    assert_eq!(
        scenario.plan().filled_qty(),
        0,
        "acceptance is not fill progress"
    );

    // 零数量“成交”不是真实成交。
    let zero = scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::ChildOrderFilled {
                order_id: OrderId(100),
                qty: 0,
                child_complete: false,
                trading_day: 0,
            },
        )
        .expect_err("zero-qty fill is rejected");
    assert!(matches!(zero, PlanError::ZeroFillQuantity { .. }));

    // 未与计划关联的订单不得推进进度。
    let unlinked = scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::ChildOrderFilled {
                order_id: OrderId(999),
                qty: 100,
                child_complete: false,
                trading_day: 0,
            },
        )
        .expect_err("fill for an unlinked order is rejected");
    assert!(matches!(
        unlinked,
        PlanError::FillFromUnknownChildOrder { .. }
    ));

    assert_eq!(scenario.plan().filled_qty(), 0);
}

#[test]
fn unknown_plan_id_reference_is_rejected() {
    let mut scenario = PlanScenario::new_buy();

    let err = scenario
        .book
        .apply(
            PlanId {
                owner: AccountId(7),
                sequence: 999,
            },
            PlanEvent::ObservedNoChange { trading_day: 0 },
        )
        .expect_err("unknown plan id must be rejected");
    assert!(matches!(
        err,
        PlanError::UnknownPlan {
            plan_id: PlanId {
                owner: AccountId(7),
                sequence: 999
            }
        }
    ));
    assert!(scenario
        .book
        .plan(PlanId {
            owner: AccountId(7),
            sequence: 999
        })
        .is_err());
}

#[test]
fn duplicate_active_plan_for_account_and_stock_is_rejected() {
    let mut scenario = PlanScenario::new_buy();

    let err = scenario
        .book
        .create(buy_open())
        .expect_err("second active plan for the same account+stock is rejected");
    assert!(matches!(err, PlanError::DuplicateActivePlan { .. }));

    // 不同账户或不同股票不受影响。
    scenario
        .book
        .create(PlanOpen {
            account: AccountId(8),
            ..buy_open()
        })
        .expect("different account is fine");
    scenario
        .book
        .create(PlanOpen {
            code: StockId(2),
            ..buy_open()
        })
        .expect("different stock is fine");
}

#[test]
fn event_time_going_backwards_is_rejected() {
    let mut scenario = PlanScenario::new_buy();
    scenario
        .book
        .apply(scenario.id, PlanEvent::ObservedNoChange { trading_day: 5 })
        .expect("observe day 5");

    let err = scenario
        .book
        .apply(scenario.id, PlanEvent::ObservedNoChange { trading_day: 3 })
        .expect_err("time cannot go backwards");
    assert!(matches!(err, PlanError::EventTimeWentBackwards { .. }));
}

#[test]
fn event_beyond_horizon_is_rejected() {
    let mut book = PlanBook::default();
    let id = book
        .create(PlanOpen {
            horizon_trading_days: 5,
            ..buy_open()
        })
        .expect("open plan");

    book.apply(
        id,
        PlanEvent::ChildOrderAccepted {
            order_id: OrderId(100),
            trading_day: 4,
        },
    )
    .expect("last valid day still accepts events");

    let err = book
        .apply(
            id,
            PlanEvent::ChildOrderFilled {
                order_id: OrderId(100),
                qty: 100,
                child_complete: false,
                trading_day: 5,
            },
        )
        .expect_err("events beyond the horizon are rejected");
    assert!(matches!(err, PlanError::EventBeyondHorizon { .. }));
}

#[test]
fn invalid_open_fields_are_rejected() {
    let mut book = PlanBook::default();

    let cases = [
        PlanOpen {
            target: PlanTarget::ShareCount(0),
            ..buy_open()
        },
        PlanOpen {
            target: PlanTarget::PositionFractionBp(10_001),
            ..buy_open()
        },
        PlanOpen {
            confidence_bp: 10_001,
            ..buy_open()
        },
        PlanOpen {
            opinion: PlanOpinion {
                signal_score_bp: 10_001,
                source: OpinionSource::Fundamental,
            },
            ..buy_open()
        },
        PlanOpen {
            horizon_trading_days: 0,
            ..buy_open()
        },
    ];
    for open in cases {
        assert!(
            book.create(open).is_err(),
            "invalid open fields must be rejected"
        );
    }
    assert!(book.create(buy_open()).is_ok());
    // 合法仓位比例目标可以表达（0..=10000bp）。
    assert!(book
        .create(PlanOpen {
            code: StockId(3),
            target: PlanTarget::PositionFractionBp(6000),
            ..buy_open()
        })
        .is_ok());
}

#[test]
fn inconsistent_plan_book_state_is_rejected_on_restore() {
    let policy = PlanPolicy::default();
    // 同一账户+股票出现两个计划。
    let mut plans = BTreeMap::new();
    plans.insert(
        PlanId {
            owner: AccountId(7),
            sequence: 0,
        },
        TradingPlan::from_open(
            PlanId {
                owner: AccountId(7),
                sequence: 0,
            },
            buy_open(),
            &policy,
        )
        .unwrap(),
    );
    plans.insert(
        PlanId {
            owner: AccountId(7),
            sequence: 1,
        },
        TradingPlan::from_open(
            PlanId {
                owner: AccountId(7),
                sequence: 1,
            },
            buy_open(),
            &policy,
        )
        .unwrap(),
    );
    let err = PlanBook::from_parts(
        policy,
        vec![OwnerSequence {
            owner: AccountId(7),
            next_sequence: Some(2),
        }],
        plans.into_values().map(Into::into).collect(),
    )
    .expect_err("duplicate account+stock must fail restore");
    assert!(matches!(err, PlanError::SaveInconsistent { .. }));

    // 计划 id 超出分配序：存档损坏。
    let mut plans = BTreeMap::new();
    plans.insert(
        PlanId {
            owner: AccountId(7),
            sequence: 5,
        },
        TradingPlan::from_open(
            PlanId {
                owner: AccountId(7),
                sequence: 5,
            },
            buy_open(),
            &policy,
        )
        .unwrap(),
    );
    let err = PlanBook::from_parts(
        policy,
        vec![OwnerSequence {
            owner: AccountId(7),
            next_sequence: Some(2),
        }],
        plans.into_values().map(Into::into).collect(),
    )
    .expect_err("id out of range must fail restore");
    assert!(matches!(err, PlanError::InvalidPlanSequence { .. }));

    // 存档契约：终止计划 + 同键后继活跃计划是合法簿（create 在旧
    // 计划终止后分配新 PlanId；索引指向最新一条）。
    let mut plans = BTreeMap::new();
    let initial = TradingPlan::from_open(
        PlanId {
            owner: AccountId(7),
            sequence: 0,
        },
        buy_open(),
        &policy,
    )
    .unwrap();
    let mut terminated_json = serde_json::to_value(initial).unwrap();
    terminated_json["status"] = serde_json::to_value(PlanStatus::Terminated {
        reason: TerminationReason::Cancelled,
    })
    .unwrap();
    let terminated: TradingPlan = serde_json::from_value(terminated_json).unwrap();
    assert!(terminated.is_terminal());
    plans.insert(
        PlanId {
            owner: AccountId(7),
            sequence: 0,
        },
        terminated,
    );
    plans.insert(
        PlanId {
            owner: AccountId(7),
            sequence: 1,
        },
        TradingPlan::from_open(
            PlanId {
                owner: AccountId(7),
                sequence: 1,
            },
            buy_open(),
            &policy,
        )
        .unwrap(),
    );
    let restored = PlanBook::from_parts(
        policy,
        vec![OwnerSequence {
            owner: AccountId(7),
            next_sequence: Some(2),
        }],
        plans.into_values().map(Into::into).collect(),
    )
    .expect("a terminated plan plus its successor for the same account+stock is a legal save");
    let account = restored
        .plan(PlanId {
            owner: AccountId(7),
            sequence: 1,
        })
        .unwrap()
        .account();
    let code = *restored
        .plan(PlanId {
            owner: AccountId(7),
            sequence: 1,
        })
        .unwrap()
        .code();
    assert_eq!(
        restored
            .active_investor_plan(account, &code)
            .map(|plan| plan.plan_id()),
        Some(PlanId {
            owner: AccountId(7),
            sequence: 1
        }),
        "the index must point at the newest plan for the key"
    );
}

/// 目标以仓位比例表达时：成交照常累计，但份额语义的自动完成/超额判定不适用，
/// 需要份额目标的显式路径。
#[test]
fn fraction_targets_accumulate_fills_without_share_completion_semantics() {
    let mut scenario = PlanScenario::from_open(PlanOpen {
        code: StockId(3),
        target: PlanTarget::PositionFractionBp(6000),
        ..buy_open()
    });
    scenario.accept_and_fill(OrderId(100), 500, 0, false);

    let plan = scenario.plan();
    assert_eq!(plan.filled_qty(), 500);
    assert_eq!(
        plan.status(),
        PlanStatus::Active,
        "no share-level completion"
    );

    let err = scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::ChildOrderExcessFilled {
                order_id: OrderId(100),
                qty: 100,
                trading_day: 0,
            },
        )
        .expect_err("excess semantics need a share target");
    assert!(matches!(
        err,
        PlanError::FractionTargetHasNoShareExcess { .. }
    ));
}

/// 方向迟滞谓词：买向需 S >= +threshold，卖向需 S <= -threshold。
#[test]
fn reverse_threshold_predicate_enforces_hysteresis() {
    let policy = PlanPolicy::default();
    use engine::plans::reverse_crosses_threshold;
    assert!(reverse_crosses_threshold(
        Side::Sell,
        Side::Buy,
        2000,
        policy.reverse_revision_threshold_bp
    ));
    assert!(!reverse_crosses_threshold(
        Side::Sell,
        Side::Buy,
        1999,
        policy.reverse_revision_threshold_bp
    ));
    assert!(reverse_crosses_threshold(
        Side::Buy,
        Side::Sell,
        -2000,
        policy.reverse_revision_threshold_bp
    ));
    assert!(!reverse_crosses_threshold(
        Side::Buy,
        Side::Sell,
        -1999,
        policy.reverse_revision_threshold_bp
    ));
    // 同向修订不受反向门槛约束。
    assert!(reverse_crosses_threshold(
        Side::Buy,
        Side::Buy,
        500,
        policy.reverse_revision_threshold_bp
    ));
    assert_eq!(policy.reverse_revision_threshold_bp, 2000);
    assert_eq!(policy.review_signal_delta_bp, 1000);
    assert_eq!(policy.review_price_change_bp, 200);
}

/// 剩余数量与到期边界：份额目标给出剩余；比例目标显式无此语义。
#[test]
fn remaining_and_horizon_helpers_are_explicit() {
    let mut scenario = PlanScenario::new_buy();
    scenario.accept_and_fill(OrderId(100), 400, 0, true);
    let plan = scenario.plan();
    assert_eq!(plan.remaining_share_qty(), Some(600));
    assert_eq!(plan.last_valid_trading_day(), 19);

    let frac_id = scenario
        .book
        .create(PlanOpen {
            code: StockId(3),
            target: PlanTarget::PositionFractionBp(6000),
            horizon_trading_days: 5,
            ..buy_open()
        })
        .unwrap();
    let frac = scenario.book.plan(frac_id).unwrap();
    assert_eq!(frac.remaining_share_qty(), None);
    assert_eq!(frac.last_valid_trading_day(), 4);

    // 暂停中的计划仍可被显式终止（风险路径）。
    let mut paused_plan_book = PlanBook::default();
    let pid = paused_plan_book.create(buy_open()).unwrap();
    paused_plan_book
        .apply(
            pid,
            PlanEvent::Paused {
                reason: PauseReason::RiskPressure,
                trading_day: 0,
            },
        )
        .unwrap();
    paused_plan_book
        .apply(
            pid,
            PlanEvent::Terminated {
                reason: TerminationReason::FundsUnavailable,
                trading_day: 0,
            },
        )
        .expect("paused plan can be terminated");
}

// ---------------------------------------------------------------------------
// 修复补测（fix pass）：到期/日终事件在有效期过后必须仍然可达。
// 缺陷：守卫先于到期语义拒绝一切 `trading_day > last_valid` 的事件，导致
// `Expired` 的成功路径不可达、错过的日终把计划永久搁浅在 Active。
// ---------------------------------------------------------------------------

/// 显式到期事件在有效期过后真正可达：越过 last_valid 即终止并清除子单引用。
#[test]
fn expired_event_after_horizon_is_reachable_and_terminates() {
    let mut scenario = PlanScenario::new_buy(); // horizon 20 → last_valid 19
    scenario
        .book
        .apply(
            scenario.id,
            PlanEvent::ChildOrderAccepted {
                order_id: OrderId(100),
                trading_day: 0,
            },
        )
        .expect("accept child");

    scenario
        .book
        .apply(scenario.id, PlanEvent::Expired { trading_day: 20 })
        .expect("explicit expiry after the horizon must succeed");
    let plan = scenario.plan();
    assert_eq!(
        plan.status(),
        PlanStatus::Terminated {
            reason: TerminationReason::HorizonExpired,
        }
    );
    assert_eq!(plan.active_child_order_id(), None);
}

/// 错过的日终补账：day-end 在有效期过后到达也不报错，直接补终止。
#[test]
fn missed_day_end_after_horizon_terminates_on_catch_up() {
    // horizon 5、created day 0 → last_valid 4；该计划的第 4 天日终被跳过。
    let mut book = PlanBook::default();
    let id = book
        .create(PlanOpen {
            horizon_trading_days: 5,
            ..buy_open()
        })
        .expect("open plan");
    book.apply(
        id,
        PlanEvent::ChildOrderAccepted {
            order_id: OrderId(100),
            trading_day: 4,
        },
    )
    .expect("accept child on the last valid day");

    book.apply(id, PlanEvent::TradingDayEnded { trading_day: 5 })
        .expect("a late day end must not strand the plan");
    let plan = book.plan(id).unwrap();
    assert_eq!(
        plan.status(),
        PlanStatus::Terminated {
            reason: TerminationReason::HorizonExpired,
        }
    );
    assert_eq!(plan.active_child_order_id(), None);
    assert_eq!(plan.filled_qty(), 0);
}

/// 经新路径（有效期过后的显式到期）终止的计划同样不可复活。
#[test]
fn plan_terminated_by_late_expiry_cannot_revive() {
    let mut book = PlanBook::default();
    let id = book
        .create(PlanOpen {
            horizon_trading_days: 5,
            ..buy_open()
        })
        .expect("open plan");
    book.apply(id, PlanEvent::Expired { trading_day: 5 })
        .expect("late expiry terminates");

    for event in [
        PlanEvent::ObservedNoChange { trading_day: 6 },
        PlanEvent::ChildOrderFilled {
            order_id: OrderId(1),
            qty: 100,
            child_complete: false,
            trading_day: 6,
        },
        PlanEvent::Paused {
            reason: PauseReason::RiskPressure,
            trading_day: 6,
        },
    ] {
        let err = book
            .apply(id, event)
            .expect_err("terminal plan rejects every event");
        assert!(
            matches!(err, PlanError::InvalidTransition { .. }),
            "expected InvalidTransition, got {err:?}"
        );
    }
}

/// 时间回拨守卫对到期/日终仍然生效（豁免的只是有效期上限）。
#[test]
fn time_backwards_guard_still_fires_for_expiry_and_day_end() {
    let mut scenario = PlanScenario::new_buy();
    scenario
        .book
        .apply(scenario.id, PlanEvent::ObservedNoChange { trading_day: 3 })
        .expect("observe day 3");

    let day_end = scenario
        .book
        .apply(scenario.id, PlanEvent::TradingDayEnded { trading_day: 2 })
        .expect_err("day end before the last event day is rejected");
    assert!(matches!(day_end, PlanError::EventTimeWentBackwards { .. }));

    let expired = scenario
        .book
        .apply(scenario.id, PlanEvent::Expired { trading_day: 2 })
        .expect_err("expiry before the last event day is rejected");
    assert!(matches!(expired, PlanError::EventTimeWentBackwards { .. }));
}

/// 其余事件越过有效期仍然拒绝：豁免不扩大到观察/成交/修订/暂停。
#[test]
fn other_events_beyond_horizon_remain_rejected_after_fix() {
    let mut scenario = PlanScenario::new_buy(); // last_valid 19
    for event in [
        PlanEvent::ObservedNoChange { trading_day: 20 },
        PlanEvent::ChildOrderFilled {
            order_id: OrderId(1),
            qty: 100,
            child_complete: false,
            trading_day: 20,
        },
        PlanEvent::Revised {
            revision: forward_revision(2000, 20),
        },
        PlanEvent::Paused {
            reason: PauseReason::RiskPressure,
            trading_day: 20,
        },
    ] {
        let err = scenario
            .book
            .apply(scenario.id, event)
            .expect_err("non-lifecycle events stay horizon-bound");
        assert!(
            matches!(err, PlanError::EventBeyondHorizon { .. }),
            "expected EventBeyondHorizon, got {err:?}"
        );
    }
}
