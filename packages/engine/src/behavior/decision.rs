//! 散户目标仓位判断内核 decide_retail_position_inner：目标仓位判断与经历调整。
//!
//! // allow: SIZE_OK — 单个目标仓位判断函数（约 600 行纯逻辑）。
//! // 函数体涵盖相互关联的行为分支，拆分时须保持目标仓位与经历调整语义。

use super::*;

use super::heuristics::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn decide_retail_position_inner(
    strategy: &StrategyData,
    style: RetailStyle,
    market: &MarketView,
    own: &SelfView,
    observations: &BehaviorMarketObservation,
    account_risk: &AccountRiskObservation,
    experience: Option<&RetailExperienceState>,
    market_minute: u64,
    rng: &mut dyn Rng,
) -> PositionDecision {
    assert!(
        strategy.stop_loss_threshold.is_finite() && strategy.stop_loss_threshold > 0.0,
        "validated retail strategy must have a positive finite stop-loss threshold"
    );
    assert!(
        strategy.take_profit_threshold.is_finite() && strategy.take_profit_threshold > 0.0,
        "validated retail strategy must have a positive finite take-profit threshold"
    );
    assert!(
        strategy.position_step_bp <= 10_000,
        "validated retail strategy must have position_step_bp in [0,10000]"
    );
    assert!(
        strategy.arrival_rate.is_finite() && (0.0..=1.0).contains(&strategy.arrival_rate),
        "validated retail strategy must have arrival_rate in [0,1]"
    );
    assert!(
        strategy.dip_threshold.is_finite() && strategy.dip_threshold > 0.0,
        "validated retail strategy must have a positive finite dip threshold"
    );
    assert!(
        strategy.volume_confirmation.is_finite() && strategy.volume_confirmation >= 0.0,
        "validated retail strategy must have a non-negative finite volume confirmation"
    );

    let broad_stress = observations
        .thirty_minute_market
        .decline_fraction
        .is_some_and(|fraction| fraction >= 0.60)
        && observations
            .thirty_minute_market
            .equal_weight_return
            .is_some_and(|value| value < 0.0);
    let position_step_fraction = f64::from(strategy.position_step_bp) / 10_000.0;

    // 账户回撤是独立于单股成本的风险事实：单一仓位可能已经反弹甚至微盈，但账户仍可能
    // 远低于其真实净值峰值。以该个体自身的止损尺度的两倍作为第一道整体去风险门槛，
    // 避免把所有轻微波动都解释为账户危机。不同风格保留不同的行动纪律（见下方）。
    let account_drawdown_pressure = account_risk
        .drawdown_from_peak
        .filter(|drawdown| drawdown.is_finite())
        .map_or(0.0, |drawdown| {
            (-drawdown / (strategy.stop_loss_threshold * 2.0)).max(0.0)
        });

    // 风险判断先于行情分支和随机到达。选择相对个人阈值压力最大的真实持仓，
    // 因而深亏后的横盘或微反弹不会把已经越线的风险隐藏掉。
    let risk_candidate = own
        .positions
        .iter()
        .filter_map(|(code, position)| {
            let risk = account_risk.positions.get(code).unwrap_or_else(|| {
                panic!("account-risk observation is missing held stock {}", code.0)
            });
            // 零或负净成本持仓没有合法的成本收益率；保留持仓权重，但不伪造 PnL 信号。
            let pnl = risk.unrealized_return?;
            let weight = risk
                .equity_weight
                .unwrap_or_else(|| panic!("held stock {} is missing its equity weight", code.0));
            let loss_pressure = (-pnl / strategy.stop_loss_threshold).max(0.0);
            let profit_pressure = (pnl / strategy.take_profit_threshold).max(0.0);
            let broad_pressure = if broad_stress && weight >= 0.50 && pnl < 0.0 {
                (-pnl / (strategy.stop_loss_threshold * 0.50)).max(0.0)
            } else {
                0.0
            };
            let giveback_pressure = risk
                .drawdown_from_position_peak
                .filter(|_| pnl > 0.0)
                .map_or(0.0, |drawdown| (-drawdown / 0.05).max(0.0));
            let pressure = loss_pressure
                .max(profit_pressure)
                .max(broad_pressure)
                .max(giveback_pressure);
            (pressure >= 1.0).then_some((
                code,
                position,
                pnl,
                weight,
                pressure,
                broad_pressure,
                giveback_pressure,
            ))
        })
        .max_by(|left, right| {
            (left.1.sellable_qty > 0)
                .cmp(&(right.1.sellable_qty > 0))
                .then_with(|| {
                    left.4
                        .partial_cmp(&right.4)
                        .expect("validated risk observations are finite")
                })
                .then_with(|| right.0.cmp(left.0))
        });

    if let Some((code, position, pnl, weight, _pressure, broad_pressure, giveback_pressure)) =
        risk_candidate
    {
        let (action, reason) = if giveback_pressure >= 1.0 {
            let action = match style {
                RetailStyle::Panic | RetailStyle::Momentum | RetailStyle::Noise => {
                    PositionAction::Reduce
                }
                RetailStyle::DipBuyer | RetailStyle::LongTerm => {
                    if rng.next_f64() < 0.40 {
                        PositionAction::Hold
                    } else {
                        PositionAction::Reduce
                    }
                }
                RetailStyle::Dormant => {
                    if rng.next_f64() < 0.90 {
                        PositionAction::Hold
                    } else {
                        PositionAction::Reduce
                    }
                }
            };
            (action, DecisionReason::ProfitGiveback)
        } else if broad_pressure >= 1.0 && pnl > -strategy.stop_loss_threshold {
            match style {
                RetailStyle::Panic | RetailStyle::Momentum => {
                    (PositionAction::Reduce, DecisionReason::BroadMarketRisk)
                }
                _ => (PositionAction::Hold, DecisionReason::BroadMarketRisk),
            }
        } else {
            threshold_action(
                style,
                pnl <= -strategy.stop_loss_threshold,
                broad_stress,
                rng,
            )
        };
        let context = RetailPositionDecisionContext::from_position_inputs(
            code,
            market,
            account_risk,
            weight,
            position.qty,
            position.sellable_qty,
        );
        let decision = context.target_for(action, reason, position_step_fraction);
        return context.apply_experience_confidence(
            decision,
            experience,
            position_step_fraction,
            rng,
        );
    }

    if account_drawdown_pressure >= 1.0 {
        // 在没有更紧急的单股止损、止盈或浮盈回吐时，优先处理可卖且权重最高的真实持仓。
        // 这不是强制所有人卖出：风格只决定如何解释同一回撤，成交仍经过 T+1 与订单簿。
        let drawdown_candidate = own
            .positions
            .iter()
            .map(|(code, position)| {
                let weight = account_risk
                    .positions
                    .get(code)
                    .unwrap_or_else(|| {
                        panic!("account-risk observation is missing held stock {}", code.0)
                    })
                    .equity_weight
                    .unwrap_or_else(|| {
                        panic!("held stock {} is missing its equity weight", code.0)
                    });
                assert!(
                    weight.is_finite() && weight > 0.0,
                    "held stock {} has invalid equity weight {weight}",
                    code.0
                );
                (code, position, weight)
            })
            .max_by(|left, right| {
                (left.1.sellable_qty > 0)
                    .cmp(&(right.1.sellable_qty > 0))
                    .then_with(|| {
                        left.2
                            .partial_cmp(&right.2)
                            .expect("validated equity weights are finite")
                    })
                    .then_with(|| right.0.cmp(left.0))
            });
        if let Some((code, position, weight)) = drawdown_candidate {
            let action = match style {
                RetailStyle::Panic => PositionAction::Exit,
                RetailStyle::Momentum => PositionAction::Reduce,
                RetailStyle::Noise => {
                    if rng.next_f64() < 0.70 {
                        PositionAction::Reduce
                    } else {
                        PositionAction::Hold
                    }
                }
                RetailStyle::DipBuyer => {
                    if rng.next_f64() < 0.65 {
                        PositionAction::Hold
                    } else {
                        PositionAction::Reduce
                    }
                }
                RetailStyle::LongTerm => {
                    if rng.next_f64() < 0.90 {
                        PositionAction::Hold
                    } else {
                        PositionAction::Reduce
                    }
                }
                RetailStyle::Dormant => {
                    if rng.next_f64() < 0.97 {
                        PositionAction::Hold
                    } else {
                        PositionAction::Reduce
                    }
                }
            };
            return RetailPositionDecisionContext::from_position_inputs(
                code,
                market,
                account_risk,
                weight,
                position.qty,
                position.sellable_qty,
            )
            .target_for(
                action,
                DecisionReason::AccountDrawdown,
                position_step_fraction,
            );
        }
    }

    if experience.is_some_and(|state| state.consecutive_failed_buys > 0)
        && matches!(style, RetailStyle::LongTerm | RetailStyle::DipBuyer)
    {
        let break_even = own
            .positions
            .iter()
            .filter(|(_, position)| position.sellable_qty > 0)
            .filter_map(|(code, position)| {
                let risk = &account_risk.positions[code];
                let pnl = risk.unrealized_return?;
                (pnl.abs() <= 0.01).then_some((code, position, risk.equity_weight))
            })
            .max_by_key(|(code, _, _)| *code);
        if let Some((code, position, weight)) = break_even {
            return RetailPositionDecisionContext::from_position_inputs(
                code,
                market,
                account_risk,
                weight.unwrap_or_else(|| {
                    panic!("held stock {} is missing its equity weight", code.0)
                }),
                position.qty,
                position.sellable_qty,
            )
            .target_for(
                PositionAction::Reduce,
                DecisionReason::BreakEvenRelief,
                position_step_fraction,
            );
        }
    }

    let Some(code) = select_observed_stock(market, own, experience, rng) else {
        return PositionDecision {
            code: None,
            action: PositionAction::Watch,
            reason: DecisionReason::NoSignal,
            target_position_fraction: 0.0,
            desired_delta_shares: 0,
            executable_delta_shares: 0,
        };
    };
    let position = own.positions.get(&code);
    let context =
        RetailPositionDecisionContext::from_observations(&code, own, market, account_risk);
    let current_fraction = context.current_fraction;
    if position.is_none()
        && experience.is_some_and(|state| state.is_in_post_exit_cooldown(&code, market_minute))
    {
        return context.target_for(
            PositionAction::Watch,
            DecisionReason::PostExitCooldown,
            position_step_fraction,
        );
    }
    let Some(path) = observations.price_paths.get(&code) else {
        panic!("behavior observation is missing market stock {}", code.0);
    };
    let Some(short_return) = path.thirty_minute.return_ratio else {
        // 集合竞价等尚无当日 30 分钟窗口的时点仍可存在独立的基础交易需求；
        // 其理由保持为历史不足，不能把随机需求伪装成趋势判断。
        if rng.next_f64() < strategy.arrival_rate {
            let action = if rng.next_f64() < 0.50 {
                if position.is_some() {
                    PositionAction::Add
                } else {
                    PositionAction::TryBuy
                }
            } else if position.is_some() {
                PositionAction::Reduce
            } else {
                PositionAction::Watch
            };
            return context.target_for(
                action,
                DecisionReason::InsufficientHistory,
                position_step_fraction,
            );
        }
        return context.target_for(
            if position.is_some() {
                PositionAction::Hold
            } else {
                PositionAction::Watch
            },
            DecisionReason::NoSignal,
            position_step_fraction,
        );
    };

    // 非风险行为仍保留到达概率；它不能再门控已经越线的止损/止盈检查。
    if rng.next_f64() >= strategy.arrival_rate {
        return context.target_for(
            if position.is_some() {
                PositionAction::Hold
            } else {
                PositionAction::Watch
            },
            DecisionReason::NoSignal,
            position_step_fraction,
        );
    }

    let prior_range = path.prior_thirty_minute_range;
    let volume_confirmed = market
        .stocks
        .get(&code)
        .expect("selected stock exists")
        .relative_volume
        >= strategy.volume_confirmation;
    let range_breakout = prior_range.is_some_and(|range| range.broke_above);
    let range_breakdown = prior_range.is_some_and(|range| range.broke_below);

    let (action, reason) = match style {
        RetailStyle::Dormant => {
            if rng.next_f64() < 0.90 {
                (
                    if position.is_some() {
                        PositionAction::Hold
                    } else {
                        PositionAction::Watch
                    },
                    DecisionReason::NoSignal,
                )
            } else {
                baseline_position_action(position.is_some(), rng)
            }
        }
        RetailStyle::LongTerm => {
            let five_day_return = path.five_day.return_ratio;
            if short_return <= -strategy.dip_threshold
                && five_day_return.is_some_and(|value| value > 0.0)
            {
                (
                    if position.is_some() {
                        PositionAction::Add
                    } else {
                        PositionAction::TryBuy
                    },
                    DecisionReason::Pullback,
                )
            } else if five_day_return.is_some_and(|value| value <= -0.10) {
                // 阶段回撤较深时，价值/长期型参与者按连续概率分批低吸（回撤越深安全边际越厚，但仍保留犹豫）。
                let drawdown = (-five_day_return.unwrap_or(0.0)).max(0.0);
                let value_buy_prob = ((drawdown - 0.08) / 0.30).clamp(0.10, 0.60);
                if rng.next_f64() < value_buy_prob {
                    (
                        if position.is_some() {
                            PositionAction::Add
                        } else {
                            PositionAction::TryBuy
                        },
                        DecisionReason::Pullback,
                    )
                } else {
                    (
                        if position.is_some() {
                            PositionAction::Hold
                        } else {
                            PositionAction::Watch
                        },
                        DecisionReason::NoSignal,
                    )
                }
            } else if position.is_some() && short_return >= 0.025 {
                // 盘中连续拉升时，长期持仓者也按连续概率逢高兑现部分筹码，为拉升提供真实换手供给。
                let trim_prob = (short_return / 0.10).clamp(0.05, 0.40);
                if rng.next_f64() < trim_prob {
                    (PositionAction::Reduce, DecisionReason::TakeProfit)
                } else {
                    (PositionAction::Hold, DecisionReason::NoSignal)
                }
            } else if rng.next_f64() < 0.70 {
                (
                    if position.is_some() {
                        PositionAction::Hold
                    } else {
                        PositionAction::Watch
                    },
                    DecisionReason::NoSignal,
                )
            } else {
                baseline_position_action(position.is_some(), rng)
            }
        }
        RetailStyle::DipBuyer => {
            let deep_drawdown = path
                .five_day
                .return_ratio
                .map_or(0.0, |v| (-v).max(0.0))
                .max((-short_return * 2.0).max(0.0));
            if (short_return <= -strategy.dip_threshold || range_breakdown) && !broad_stress {
                (
                    if position.is_some() {
                        PositionAction::Add
                    } else {
                        PositionAction::TryBuy
                    },
                    if range_breakdown && short_return > -strategy.dip_threshold {
                        DecisionReason::RangeBreakdown
                    } else {
                        DecisionReason::Pullback
                    },
                )
            } else if broad_stress && deep_drawdown >= 0.06 {
                // 即使大盘普跌，区间深度回撤仍会按连续概率激发抄底承接，避免买盘一刀切枯竭。
                let dip_prob = ((deep_drawdown - 0.05) / 0.25).clamp(0.08, 0.75);
                if rng.next_f64() < dip_prob {
                    (
                        if position.is_some() {
                            PositionAction::Add
                        } else {
                            PositionAction::TryBuy
                        },
                        DecisionReason::Pullback,
                    )
                } else {
                    (
                        if position.is_some() {
                            PositionAction::Hold
                        } else {
                            PositionAction::Watch
                        },
                        DecisionReason::NoSignal,
                    )
                }
            } else if position.is_some() && short_return >= 0.015 {
                // 抄底型持仓者在盘中拉升途中按连续概率做T高抛，形成拉升放量卖盘。
                let take_prob = (short_return / 0.06).clamp(0.08, 0.65);
                if rng.next_f64() < take_prob {
                    (PositionAction::Reduce, DecisionReason::TakeProfit)
                } else {
                    (PositionAction::Hold, DecisionReason::NoSignal)
                }
            } else if rng.next_f64() < 0.60 {
                (
                    if position.is_some() {
                        PositionAction::Hold
                    } else {
                        PositionAction::Watch
                    },
                    DecisionReason::NoSignal,
                )
            } else {
                baseline_position_action(position.is_some(), rng)
            }
        }
        RetailStyle::Momentum => {
            if (short_return >= strategy.dip_threshold || range_breakout) && volume_confirmed {
                (
                    if position.is_some() {
                        PositionAction::Add
                    } else {
                        PositionAction::TryBuy
                    },
                    if range_breakout && short_return < strategy.dip_threshold {
                        DecisionReason::RangeBreakout
                    } else {
                        DecisionReason::Momentum
                    },
                )
            } else if (short_return <= -strategy.dip_threshold || range_breakdown)
                && position.is_some()
            {
                (
                    PositionAction::Reduce,
                    if range_breakdown && short_return > -strategy.dip_threshold {
                        DecisionReason::RangeBreakdown
                    } else {
                        DecisionReason::Momentum
                    },
                )
            } else {
                (
                    if position.is_some() {
                        PositionAction::Hold
                    } else {
                        PositionAction::Watch
                    },
                    DecisionReason::NoSignal,
                )
            }
        }
        RetailStyle::Panic => {
            if broad_stress && position.is_some() && current_fraction >= 0.50 {
                (PositionAction::Reduce, DecisionReason::BroadMarketRisk)
            } else {
                if rng.next_f64() < 0.50 {
                    (
                        if position.is_some() {
                            PositionAction::Hold
                        } else {
                            PositionAction::Watch
                        },
                        if broad_stress {
                            DecisionReason::BroadMarketRisk
                        } else {
                            DecisionReason::NoSignal
                        },
                    )
                } else {
                    baseline_position_action(position.is_some(), rng)
                }
            }
        }
        RetailStyle::Noise => {
            // 连续动态对手盘：综合 30 分钟变动与当日涨跌幅（防止深跌后横盘忘记抄底）。
            // 横盘维持 50/50 买卖平衡；拉升时持仓者卖出意愿连续上升（放量卖盘），下跌时买入意愿连续上升（抄底承接）。
            let intraday_ret = path.intraday.return_ratio.unwrap_or(short_return);
            let combined_ret = short_return * 0.5 + intraday_ret * 0.5;
            let rally_bias = (combined_ret / 0.05).clamp(-0.40, 0.40);
            let buy_prob = (0.50 - rally_bias).clamp(0.10, 0.90);
            if rng.next_f64() < buy_prob {
                (
                    if position.is_some() {
                        PositionAction::Add
                    } else {
                        PositionAction::TryBuy
                    },
                    if combined_ret <= -0.005 {
                        DecisionReason::Pullback
                    } else {
                        DecisionReason::BaselinePositioning
                    },
                )
            } else if position.is_some() {
                (
                    PositionAction::Reduce,
                    if combined_ret >= 0.005 {
                        DecisionReason::TakeProfit
                    } else {
                        DecisionReason::BaselinePositioning
                    },
                )
            } else {
                (PositionAction::Watch, DecisionReason::BaselinePositioning)
            }
        }
    };
    let decision = context.target_for(action, reason, position_step_fraction);
    context.apply_experience_confidence(decision, experience, position_step_fraction, rng)
}

/// 盘中与开局前史共用个体触线后的动作分布。
pub(crate) fn threshold_action(
    style: RetailStyle,
    stop_loss: bool,
    broad_stress: bool,
    rng: &mut dyn Rng,
) -> (PositionAction, DecisionReason) {
    if stop_loss {
        let action = match style {
            RetailStyle::Panic => PositionAction::Exit,
            RetailStyle::Momentum => PositionAction::Reduce,
            RetailStyle::Noise => {
                if rng.next_f64() < 0.70 {
                    PositionAction::Reduce
                } else {
                    PositionAction::Hold
                }
            }
            RetailStyle::DipBuyer => {
                if broad_stress {
                    PositionAction::Reduce
                } else if rng.next_f64() < 0.80 {
                    PositionAction::Add
                } else {
                    PositionAction::Reduce
                }
            }
            RetailStyle::LongTerm => {
                if rng.next_f64() < 0.95 {
                    PositionAction::Hold
                } else {
                    PositionAction::Reduce
                }
            }
            RetailStyle::Dormant => {
                if rng.next_f64() < 0.98 {
                    PositionAction::Hold
                } else {
                    PositionAction::Reduce
                }
            }
        };
        (action, DecisionReason::PositionRisk)
    } else {
        let action = match style {
            RetailStyle::Momentum | RetailStyle::Panic => PositionAction::Exit,
            RetailStyle::Noise | RetailStyle::DipBuyer => PositionAction::Reduce,
            RetailStyle::LongTerm => {
                if rng.next_f64() < 0.90 {
                    PositionAction::Hold
                } else {
                    PositionAction::Reduce
                }
            }
            RetailStyle::Dormant => {
                if rng.next_f64() < 0.98 {
                    PositionAction::Hold
                } else {
                    PositionAction::Reduce
                }
            }
        };
        (action, DecisionReason::TakeProfit)
    }
}
