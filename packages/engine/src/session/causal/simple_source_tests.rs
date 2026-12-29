//! 用真实名册校验 Simple 的来源，不能借用 Real 的个人观察或机构计划。
use super::*;
use crate::runtime::diagnostics::{DeskCausalFact, DeskCausalKind, DeskQuote, OperationSource};
use crate::runtime::retail_lifecycle::BatchContext;

#[test]
fn simple_source_checks_owner_mode_and_clock_for_both_actions() {
    for mode in [crate::StrategyMode::Simple, crate::StrategyMode::Real] {
        let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
        setup.npcs.retail_count = 1;
        setup.stocks[0].float_shares = 100_000;
        setup.config.strategy_mode = mode;
        let mut game = GameSession::new(setup, 42).unwrap();
        let driver = crate::runtime::drive::RuntimeDriver::from_session(&mut game).unwrap();
        for kind in [AccountKind::Retail, AccountKind::Inst] {
            let index = driver
                .resting_id_map_handle()
                .iter()
                .position(|id| game.account(*id).unwrap().kind() == kind)
                .unwrap();
            let width = driver.accounts_per_group();
            let owner = ((index / width) as u16, (index % width) as u32);
            let tick = 1;
            let translate = |role, observed_tick, cancel| {
                let source = OperationSource::SimpleNpc {
                    kind: role,
                    observed_tick,
                };
                let order = (0, 1);
                let action = if cancel {
                    DeskCausalKind::Cancelled {
                        order,
                        owner,
                        qty: 100,
                        source,
                    }
                } else {
                    DeskCausalKind::Submitted {
                        order,
                        owner,
                        side: crate::Side::Buy,
                        qty: 100,
                        source,
                        before: DeskQuote {
                            bid_cents: None,
                            ask_cents: None,
                            bid_depth: 0,
                            ask_depth: 0,
                        },
                    }
                };
                let fact = DeskCausalFact {
                    context: BatchContext::Tick {
                        tick,
                        round: 0,
                        stock: 0,
                    },
                    kind: action,
                };
                game.translate_runtime_causal(&driver, tick, &[fact], &[], &game.state.plans, None)
            };
            for cancel in [true, false] {
                let other = if kind == AccountKind::Inst {
                    AccountKind::Retail
                } else {
                    AccountKind::Inst
                };
                assert!(translate(other, tick, cancel).is_err());
                assert!(translate(kind, tick + 1, cancel).is_err());
                let valid = translate(kind, tick, cancel);
                if mode == crate::StrategyMode::Real {
                    assert!(valid.is_err());
                } else if cancel {
                    assert!(matches!(
                        valid.unwrap().0.as_slice(),
                        [CausalFactKind::Terminated {
                            reason: Termination::Voluntary,
                            ..
                        }]
                    ));
                } else {
                    assert!(matches!(valid.unwrap().0.as_slice(),
                        [CausalFactKind::Quote(_), CausalFactKind::Submitted(origin)]
                        if origin.plan.is_none() && origin.decision.is_none() &&
                           origin.motive == Some(OrderMotive::SimpleNpc { kind })));
                }
            }
        }
    }
}
