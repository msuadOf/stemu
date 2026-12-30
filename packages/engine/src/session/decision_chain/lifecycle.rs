//! 在固定账户/市场观察与当前计划/母单事实之间执行本次单账户复核。

use super::*;

/// 开仓动作派生（D3a-2c 件4 提取共享）：`assess_one` 的无计划分支与组线程
/// Lifecycle 消费（开仓路径）调用同一函数——PlanOpen 字段不得分叉。
///
/// 输入全部显式参数化（无会话借用）：评估面（价格/持仓/权益/信号）、信念面
/// （entry/权重）、策略面（链参数/风格/相位）、计划面（迟滞阈值/交易日/lot/
/// 可持有上限）；`initial_urgency` 由调用方包装（session 版=
/// `initial_plan_urgency`；组内版=同一 `assess_urgency` 输入投影）。
pub(crate) struct OpenPositionAssessment<'a> {
    pub(crate) account: AccountId,
    pub(crate) code: &'a StockId,
    pub(crate) price: Money,
    pub(crate) held_qty: u64,
    pub(crate) equity: Money,
    pub(crate) score: Option<crate::plans::SignalScore>,
    pub(crate) fundamental_ready: bool,
}

pub(crate) struct OpenPositionPolicy<'a> {
    pub(crate) belief: &'a BeliefBook,
    pub(crate) reverse_revision_threshold_bp: i32,
    pub(crate) chain_params: &'a crate::strategy::BeliefChainParams,
    pub(crate) style: Option<crate::strategy::InstitutionStyle>,
    pub(crate) phase_continuous: bool,
    pub(crate) trading_day: u64,
    pub(crate) lot: u32,
    pub(crate) max_holdable_shares: u64,
}

pub(crate) fn open_position_action(
    assessment: OpenPositionAssessment<'_>,
    policy: OpenPositionPolicy<'_>,
    initial_urgency: impl FnOnce(Side, u32, u32) -> Urgency,
) -> Option<PlanOpen> {
    let OpenPositionAssessment {
        account,
        code,
        price,
        held_qty,
        equity,
        score,
        fundamental_ready,
    } = assessment;
    let OpenPositionPolicy {
        belief,
        reverse_revision_threshold_bp,
        chain_params,
        style,
        phase_continuous,
        trading_day,
        lot,
        max_holdable_shares,
    } = policy;
    // ActiveTrader 仅连续相位开仓（日内风格）。
    if style == Some(crate::strategy::InstitutionStyle::ActiveTrader) && !phase_continuous {
        return None;
    }
    // 方向迟滞：阈值内不开仓。
    let direction = match (fundamental_ready, score) {
        (true, Some(score)) if score.value() >= reverse_revision_threshold_bp => Some(Side::Buy),
        (true, Some(score)) if score.value() <= -reverse_revision_threshold_bp => Some(Side::Sell),
        _ => None,
    }?;
    // 机构退出后再入场冷却：刚止盈或清仓退出的机构在冷却交易日内不立刻追高买回，
    // 从而让低目标价先止盈的机构留在场外，与高目标价仍在建仓的机构自然形成多空分歧与换手震荡。
    if direction == Side::Buy && held_qty == 0 {
        if let Some(last_exit) = belief
            .experience()
            .feedback
            .exit_records
            .iter_rev()
            .find(|record| record.code == *code)
        {
            let cooldown_days = match style {
                Some(
                    crate::strategy::InstitutionStyle::DeepValue
                    | crate::strategy::InstitutionStyle::Defensive,
                ) => 3,
                Some(
                    crate::strategy::InstitutionStyle::Balanced
                    | crate::strategy::InstitutionStyle::Growth,
                ) => 2,
                Some(crate::strategy::InstitutionStyle::ActiveTrader) => {
                    u64::from(last_exit.realized_profit)
                }
                None => 1,
            };
            if trading_day < last_exit.moment.trading_day.saturating_add(cooldown_days) {
                return None;
            }
        }
    }
    let target_qty = match (score, fundamental_ready) {
        (Some(score), true) => {
            // 权益非正（零现金零市值——组内 belief 位可评估到达）时零
            // 权重除零显式跳过：无权益账户无仓可开（语义正确且不静默
            // ——开仓评估对无权益账户恒 None）。此前除零 panic 由组线程
            // 运输杀死整个 tick（step_frame 接轨后 multi_stock fixture
            // 显红——旧管线决策门不触达该账户，组内 belief 链触达）。
            if equity.cents() <= 0 {
                return None;
            }
            let position_value = price
                .mul_shares(held_qty)
                .unwrap_or_else(|error| panic!("position value failed for {account:?}: {error}"));
            let current_weight_bp = u32::try_from(
                (i128::from(position_value.cents()) * 10_000 / i128::from(equity.cents()))
                    .clamp(0, 10_000),
            )
            .expect("clamped weight fits u32");
            crate::plans::CandidateTargetProposal::from_score(
                current_weight_bp,
                score,
                chain_params.position_step_bp,
                equity,
                price,
                max_holdable_shares,
                lot,
            )
            .map(|proposal| proposal.target_qty())
            .unwrap_or_else(|error| match error {
                CandidateError::InvalidPositionFraction { .. } => {
                    panic!("target weight failed for {account:?} {code:?}: {error}")
                }
                _ => panic!("target quantity failed for {account:?} {code:?}: {error}"),
            })
        }
        _ => 0,
    };
    let delta = desired_delta_shares(direction, target_qty, held_qty, lot)?;
    let entry = belief.entry(code);
    if entry.is_none() && belief.analysis().weights().fundamental_bp() > 0 {
        return None;
    }
    let intraday = style == Some(crate::strategy::InstitutionStyle::ActiveTrader);
    let mut open = PlanOpen {
        account,
        code: *code,
        direction,
        target: PlanTarget::ShareCount(delta),
        opinion: PlanOpinion {
            signal_score_bp: score.map(|value| value.value()).unwrap_or_default(),
            source: OpinionSource::Blended,
        },
        confidence_bp: entry.map_or(5_000, |value| u32::from(value.confidence_bp)),
        urgency: Urgency::Normal,
        horizon_trading_days: if intraday {
            1
        } else {
            u32::from(
                entry
                    .expect("fundamental plan has a belief entry")
                    .horizon_trading_days,
            )
            .max(1)
        },
        created_trading_day: trading_day,
    };
    // 日内活跃机构（ActiveTrader）的 horizon=1 是其正常日内周期，不是跨日计划的到期强平；
    // 开仓保持 Normal 逐档吃单，避免关闭价格笼子时无估值账户一开仓就以涨跌停价扫穿盘口。
    open.urgency = if intraday {
        Urgency::Normal
    } else {
        initial_urgency(direction, open.confidence_bp, open.horizon_trading_days)
    };
    Some(open)
}

/// D3b 件 4：复核宿主面（session/组线程共用的回调集——assess_one 的
/// 会话依赖参数化；两宿主实现同一 trait，行为不得分叉）。
pub(crate) trait PlanReviewHost {
    /// 报价期紧迫度+风险评估（plan_execution_urgency_at_view 等价）。
    fn urgency_at_view(
        &self,
        plan: &TradingPlan,
        return_30min_bp: Option<i32>,
        return_1min_bp: Option<i32>,
    ) -> (
        crate::plans::UrgencyAssessment,
        crate::plans::urgency::risk::RiskUrgencyAssessment,
    );
    /// 复审事实（price, acquired 数——information 记录计数）。
    fn review_facts(&self, account: AccountId, code: &StockId) -> (Money, u32);
    /// 复审资源（现金/冻结/持仓/T+1）。
    fn review_resources(&self, account: AccountId, code: &StockId)
        -> crate::plans::ReviewResources;
    /// 当前相位可撤（连续段）。
    fn child_cancellable_now(&self) -> bool;
    /// 初始紧迫度（开仓分支输入）。
    fn initial_urgency(&self, direction: Side, confidence_bp: u32, horizon: u32) -> Urgency;
    /// 分钟收盘序列（价格路径观察输入）。
    fn minute_closes(&self, code: &StockId) -> &[crate::observation::MarketMinuteClose];
    /// DeepValue 风格位（开仓分支 style 输入）。
    fn belief_style(&self) -> Option<crate::strategy::InstitutionStyle>;
    /// 连续相位判定（开仓分支）。
    fn phase_continuous(&self) -> bool;
    /// 紧迫度策略（recovery 评估输入）。
    fn urgency_policy(&self) -> &crate::plans::UrgencyPolicy;
    /// 机构行为评估（暂停恢复分支——risk_pressure_pause 面；两宿主
    /// 各自组装 assess_institution_behavior 输入）。
    fn institution_behavior(
        &self,
        belief: &BeliefBook,
        code: &StockId,
        paused: Option<crate::plans::PauseReason>,
    ) -> super::super::institutional_behavior::InstitutionBehavior;
    /// 每股可持有上限（发行总股本，u32 收敛——宿主权威）。
    fn max_holdable_shares(&self, code: &StockId) -> u64;
}

/// 复核只拥有本次派生事实；PlanBook、母单与个人状态仍由私有 candidate 持有。
/// D3b 件 4：session 依赖收敛为 `total_shares` 回调——结构 pub(crate)
/// 化供组线程直接组装（两宿主共用 assess_one 决策核）。
pub(crate) struct PlanLifecycleReview<'a> {
    pub(crate) account: AccountId,
    pub(crate) market: &'a MarketView,
    pub(crate) plans: &'a PlanBook,
    pub(crate) held_by_code: BTreeMap<StockId, u64>,
    pub(crate) equity: Money,
    pub(crate) belief: &'a BeliefBook,
    pub(crate) chain_params: crate::strategy::BeliefChainParams,
    pub(crate) stock_days: BTreeMap<StockId, Option<u64>>,
    pub(crate) lot: u32,
}

impl<'a> PlanLifecycleReview<'a> {
    pub(super) fn capture(
        session: &'a GameSession,
        account: AccountId,
        market: &'a MarketView,
        plans: &'a PlanBook,
    ) -> Option<Self> {
        let held_by_code = session
            .state
            .accounts
            .get(&account)
            .unwrap_or_else(|| panic!("belief account {account:?} must exist"))
            .positions()
            .iter()
            .map(|(code, position)| (*code, position.qty()))
            .collect();
        let equity = session
            .account_equity(account)
            .unwrap_or_else(|error| panic!("equity for {account:?} failed: {error}"));
        if equity.cents() <= 0 {
            return None;
        }
        let belief = session
            .state
            .belief_participants
            .get(&account)
            .map(|participant| participant.belief())
            .unwrap_or_else(|| panic!("belief account {account:?} must have a belief book"));
        Some(Self {
            account,
            market,
            plans,
            held_by_code,
            equity,
            belief,
            chain_params: session.chain_strategy_params(account),
            stock_days: session
                .stock_calendar_days()
                .unwrap_or_else(|error| panic!("计划复审 Calendar 输入失败：{error}")),
            lot: session.state.setup.config.lot_size,
        })
    }

    pub(crate) fn collect(
        &self,
        host: &dyn PlanReviewHost,
        assessments: &BTreeMap<StockId, CandidateAssessment>,
    ) -> Vec<PlanLifecycleAction> {
        let mut actions = Vec::with_capacity(assessments.len());
        if self.equity.cents() <= 0 {
            return actions;
        }
        for (code, assessment) in assessments {
            actions.extend(self.assess_one(host, code, assessment));
        }
        actions
    }

    fn compute_target_qty(
        &self,
        host: &dyn PlanReviewHost,
        code: &StockId,
        current_weight_bp: u32,
        score: crate::plans::SignalScore,
        price: Money,
    ) -> u64 {
        crate::plans::CandidateTargetProposal::from_score(
            current_weight_bp,
            score,
            self.chain_params.position_step_bp,
            self.equity,
            price,
            host.max_holdable_shares(code),
            self.lot,
        )
        .map(|proposal| proposal.target_qty())
        .unwrap_or_else(|error| match error {
            CandidateError::InvalidPositionFraction { .. } => panic!(
                "target weight failed for {:?} {code:?}: {error}",
                self.account
            ),
            _ => panic!(
                "target quantity failed for {:?} {code:?}: {error}",
                self.account
            ),
        })
    }

    fn assess_one(
        &self,
        host: &dyn PlanReviewHost,
        code: &StockId,
        assessment: &CandidateAssessment,
    ) -> Vec<PlanLifecycleAction> {
        let mut actions = Vec::new();
        let id = self.account;
        let market_view = self.market;
        let plans = self.plans;
        let Some(trading_day) = *self
            .stock_days
            .get(code)
            .expect("复审证券必须属于实际 Calendar catalog")
        else {
            return actions;
        };
        let lot = self.lot;
        let held_by_code = &self.held_by_code;
        let equity = self.equity;
        let belief = self.belief;

        let view = market_view
            .stocks
            .get(code)
            .unwrap_or_else(|| panic!("candidate {code:?} must have a market view"));
        let price = view.last_price;
        let held_qty = held_by_code.get(code).copied().unwrap_or(0);
        let position_value = price
            .mul_shares(held_qty)
            .unwrap_or_else(|error| panic!("position value failed for {id:?}: {error}"));
        let current_weight_bp = u32::try_from(
            (i128::from(position_value.cents()) * 10_000 / i128::from(equity.cents()))
                .clamp(0, 10_000),
        )
        .expect("clamped weight fits u32");
        let score = match assessment {
            CandidateAssessment::Scored { score, .. } => Some(*score),
            CandidateAssessment::InsufficientInformation { .. } => None,
        };
        // ActiveTrader has zero fundamental weight; its plan must not require
        // a valuation it never uses. Other styles still require personal value.
        let fundamental_ready = belief.analysis().weights().fundamental_bp() == 0
            || belief
                .entry(code)
                .is_some_and(|entry| matches!(entry.valuation, ValuationOutcome::Available { .. }));
        let direction = match (fundamental_ready, score) {
            (true, Some(score))
                if score.value() >= plans.policy().reverse_revision_threshold_bp =>
            {
                Some(Side::Buy)
            }
            (true, Some(score))
                if score.value() <= -plans.policy().reverse_revision_threshold_bp =>
            {
                Some(Side::Sell)
            }
            _ => None,
        };
        let target_qty = match (score, fundamental_ready) {
            (Some(score), true) => {
                self.compute_target_qty(host, code, current_weight_bp, score, price)
            }
            _ => 0,
        };
        let active = plans.active_investor_plan(id, code).cloned();
        match active {
            Some(plan) => {
                let plan_id = plan.plan_id();
                if plan.is_terminal() || trading_day > plan.last_valid_trading_day() {
                    return actions; // 日终扫描负责到期终止
                }
                let path = crate::observation::build_price_path_observation(
                    host.minute_closes(code),
                    &[],
                    None,
                )
                .unwrap_or_else(|error| {
                    panic!("plan urgency path failed for {id:?} {code:?}: {error}")
                });
                let (urgency, _risk) = host.urgency_at_view(
                    &plan,
                    ratio_to_bp(path.thirty_minute.return_ratio),
                    ratio_to_bp(path.one_minute.return_ratio),
                );
                if plan.direction() == Side::Sell
                    && urgency.reason != crate::plans::UrgencyReason::RiskReductionDrawdown
                    && score.is_some_and(|s| {
                        // 本人已有分析但当前无法估值时，仍按非负综合分撤回旧卖单。
                        if !fundamental_ready {
                            return belief.entry(code).is_some()
                                && host.belief_style().is_some()
                                && s.value() >= 0;
                        }
                        // 日内机构不依赖估值。看多即可放弃普通减持，无须买够一手。
                        // 能反向建仓时留给下方重组，避免先终止而丢失反手。
                        s.value() > 0
                            && belief.analysis().weights().fundamental_bp() == 0
                            && matches!(
                                belief.profile(),
                                crate::strategy::StrategyProfile::Institution(
                                    crate::strategy::InstitutionStyle::ActiveTrader
                                )
                            )
                            && (direction != Some(Side::Buy)
                                || desired_delta_shares(Side::Buy, target_qty, held_qty, lot)
                                    .is_none())
                    })
                {
                    let child_order_id = plan.active_child_order_id();
                    if child_order_id.is_none() || host.child_cancellable_now() {
                        actions.push(PlanLifecycleAction::Terminate {
                            plan_id,
                            code: *code,
                            child_order_id,
                            reason: TerminationReason::Cancelled,
                            trading_day,
                        });
                    }
                    return actions;
                }
                let reversing_to_sell = plan.direction() == Side::Buy
                    && direction == Some(Side::Sell)
                    && score.is_some_and(|score| {
                        reverse_crosses_threshold(
                            plan.direction(),
                            Side::Sell,
                            score.value(),
                            plans.policy().reverse_revision_threshold_bp,
                        )
                    });
                if plan.direction() == Side::Buy
                    && fundamental_ready
                    && score.is_some_and(|value| value.value() <= 0)
                    && !reversing_to_sell
                {
                    let opinion = PlanOpinion {
                        signal_score_bp: score.expect("withdrawal requires a known score").value(),
                        source: OpinionSource::Blended,
                    };
                    if opinion != plan.opinion() || urgency.urgency != plan.urgency() {
                        actions.push(PlanLifecycleAction::Revise {
                            plan_id,
                            revision: PlanRevision {
                                reason: RevisionReason::SignalShift,
                                trading_day,
                                direction: plan.direction(),
                                target: plan.target(),
                                opinion,
                                confidence_bp: plan.confidence_bp(),
                                urgency: urgency.urgency,
                                below_filled_rationale: None,
                            },
                        });
                    }
                    let child_order_id = plan.active_child_order_id();
                    if child_order_id.is_none() || host.child_cancellable_now() {
                        actions.push(PlanLifecycleAction::Terminate {
                            plan_id,
                            code: *code,
                            child_order_id,
                            reason: TerminationReason::Cancelled,
                            trading_day,
                        });
                    }
                    return actions;
                }
                if !reversing_to_sell {
                    match plan.status() {
                        PlanStatus::Active => {
                            if let PauseAssessment::PauseAndRequestCancel(reason) = urgency.pause {
                                actions.push(PlanLifecycleAction::ExecutionState {
                                    plan_id,
                                    event: PlanEvent::Paused {
                                        reason,
                                        trading_day,
                                    },
                                });
                                return actions;
                            }
                        }
                        PlanStatus::Paused { reason } => {
                            if reason != crate::plans::PauseReason::RiskPressure
                                && matches!(
                                    urgency.pause,
                                    PauseAssessment::PauseAndRequestCancel(
                                        crate::plans::PauseReason::RiskPressure
                                    )
                                )
                            {
                                actions.push(PlanLifecycleAction::ExecutionState {
                                    plan_id,
                                    event: PlanEvent::Paused {
                                        reason: crate::plans::PauseReason::RiskPressure,
                                        trading_day,
                                    },
                                });
                                return actions;
                            }
                            let behavior = host.institution_behavior(belief, code, Some(reason));
                            let pause = if reason == crate::plans::PauseReason::RiskPressure
                                && behavior.risk_pressure_pause.is_none()
                            {
                                PauseAssessment::Unavailable {
                                    reason:
                                        "missing own equity observation for risk-pressure recovery"
                                            .to_owned(),
                                }
                            } else {
                                urgency.pause
                            };
                            let recovery = score.filter(|_| fundamental_ready).map(|score| {
                                assess_recovery(
                                    &RecoveryInputs {
                                        is_next_own_observation: true,
                                        pause,
                                        signal_score_bp: score.value(),
                                    },
                                    host.urgency_policy(),
                                )
                                .unwrap_or_else(|error| {
                                    panic!("plan recovery failed for {plan_id:?}: {error}")
                                })
                            });
                            match recovery {
                                Some(RecoveryAssessment::Resume) => {
                                    actions.push(PlanLifecycleAction::ExecutionState {
                                        plan_id,
                                        event: PlanEvent::Resumed {
                                            reason: ResumeReason::TriggerCleared,
                                            trading_day,
                                        },
                                    });
                                }
                                Some(RecoveryAssessment::ReviseOrTerminate) => {
                                    let reviewed_score =
                                        score.expect("recovery review requires a known signal");
                                    let withdraw_buy = plan.direction() == Side::Buy
                                        && reviewed_score.value() <= 0;
                                    if plan.direction() == Side::Buy {
                                        let opinion = PlanOpinion {
                                            signal_score_bp: reviewed_score.value(),
                                            source: OpinionSource::Blended,
                                        };
                                        if opinion != plan.opinion()
                                            || urgency.urgency != plan.urgency()
                                        {
                                            actions.push(PlanLifecycleAction::Revise {
                                                plan_id,
                                                revision: PlanRevision {
                                                    reason: RevisionReason::SignalShift,
                                                    trading_day,
                                                    direction: plan.direction(),
                                                    target: plan.target(),
                                                    opinion,
                                                    confidence_bp: plan.confidence_bp(),
                                                    urgency: urgency.urgency,
                                                    below_filled_rationale: None,
                                                },
                                            });
                                        } else {
                                            actions.push(PlanLifecycleAction::Observe {
                                                plan_id,
                                                trading_day,
                                            });
                                        }
                                        if withdraw_buy {
                                            let child_order_id = plan.active_child_order_id();
                                            if child_order_id.is_none()
                                                || host.child_cancellable_now()
                                            {
                                                actions.push(PlanLifecycleAction::Terminate {
                                                    plan_id,
                                                    code: *code,
                                                    child_order_id,
                                                    reason: TerminationReason::Cancelled,
                                                    trading_day,
                                                });
                                            }
                                        }
                                        return actions;
                                    }
                                }
                                _ => {
                                    actions.push(PlanLifecycleAction::Observe {
                                        plan_id,
                                        trading_day,
                                    });
                                    return actions;
                                }
                            }
                        }
                        _ => unreachable!("active plan index excludes terminal states"),
                    }
                }
                let Some(score) = score.filter(|_| fundamental_ready) else {
                    actions.push(PlanLifecycleAction::Observe {
                        plan_id,
                        trading_day,
                    });
                    return actions;
                };
                let new_direction = direction.unwrap_or(plan.direction());
                let flip = new_direction != plan.direction();
                if flip
                    && !reverse_crosses_threshold(
                        plan.direction(),
                        new_direction,
                        score.value(),
                        plans.policy().reverse_revision_threshold_bp,
                    )
                {
                    actions.push(PlanLifecycleAction::Observe {
                        plan_id,
                        trading_day,
                    });
                    return actions;
                }
                let Some(delta) = desired_delta_shares(new_direction, target_qty, held_qty, lot)
                else {
                    actions.push(PlanLifecycleAction::Observe {
                        plan_id,
                        trading_day,
                    });
                    return actions;
                };
                let confidence = belief
                    .entry(code)
                    .map(|entry| u32::from(entry.confidence_bp))
                    .unwrap_or(5_000);
                let reviewed_plan = plan.review_preview(new_direction, confidence);
                let (reviewed_urgency, _) = host.urgency_at_view(
                    &reviewed_plan,
                    ratio_to_bp(path.thirty_minute.return_ratio),
                    ratio_to_bp(path.one_minute.return_ratio),
                );
                let opinion = PlanOpinion {
                    signal_score_bp: score.value(),
                    source: OpinionSource::Blended,
                };
                let same_direction = !flip;
                let (_, acquired_count) = host.review_facts(id, code);
                let price_shift_bp = plan.review().last_review_price.map(|reviewed| {
                    (i128::from(price.cents()) - i128::from(reviewed.cents())).abs() * 10_000
                        / i128::from(reviewed.cents())
                });
                let quiet = same_direction
                    && (score.value() - plan.opinion().signal_score_bp).abs()
                        < plan.review().min_signal_delta_bp
                    && price_shift_bp.is_some_and(|change| {
                        change < i128::from(plan.review().min_price_change_bp)
                    })
                    && acquired_count == plan.review().last_review_acquired_count
                    && plan.review().last_review_resources == Some(host.review_resources(id, code))
                    && plan.confidence_bp() == confidence
                    && plan.urgency() == reviewed_urgency.urgency;
                if quiet {
                    actions.push(PlanLifecycleAction::Observe {
                        plan_id,
                        trading_day,
                    });
                    return actions;
                }
                // delta 已按最新持仓算出，表示尚需成交的股数。计划簿保存本方向的
                // 累计目标，只有 ReverseRestart 会清空旧方向的成交进度。
                let filled = if flip { 0 } else { plan.filled_qty() };
                let total = filled.checked_add(delta)
                    .filter(|&qty| qty <= crate::orderbook::js_safe_u64::MAX)
                    .unwrap_or_else(|| panic!("计划 {plan_id:?} 累计目标超出存档可表示范围：已成交 {filled} 股，尚需 {delta} 股"));
                let target = PlanTarget::ShareCount(total);
                let unchanged = same_direction
                    && plan.target() == target
                    && plan.confidence_bp() == confidence
                    && plan.urgency() == reviewed_urgency.urgency
                    && plan.opinion() == opinion;
                if unchanged {
                    actions.push(PlanLifecycleAction::Observe {
                        plan_id,
                        trading_day,
                    });
                    return actions;
                }
                let revision = PlanRevision {
                    reason: RevisionReason::SignalShift,
                    trading_day,
                    direction: new_direction,
                    target,
                    opinion,
                    confidence_bp: confidence,
                    urgency: reviewed_urgency.urgency,
                    below_filled_rationale: None,
                };
                // 在途余量尚未成交。反向或旧单余量超过新需求时，先经真实路由撤单。
                let child_order_id = plan.active_child_order_id();
                let child_exceeds_need = plan
                    .active_child_remaining_qty()
                    .is_some_and(|remaining| remaining > delta);
                if flip || child_exceeds_need {
                    if child_order_id.is_some() && !host.child_cancellable_now() {
                        actions.push(PlanLifecycleAction::Observe {
                            plan_id,
                            trading_day,
                        });
                        return actions;
                    }
                    actions.push(PlanLifecycleAction::Restructure {
                        account: id,
                        plan_id,
                        code: *code,
                        child_order_id,
                        terminating: false,
                        revision,
                    });
                    return actions;
                }
                actions.push(PlanLifecycleAction::Revise { plan_id, revision });
            }
            None => {
                if plans.active_entry(id, code).is_some() {
                    return actions;
                }
                // D3a-2c 件4：开仓分支提取共享（与组线程 Lifecycle 消费同一
                // 函数）——行为保持（参数自本复核面提取）。
                let open = open_position_action(
                    OpenPositionAssessment {
                        account: id,
                        code,
                        price,
                        held_qty,
                        equity,
                        score,
                        fundamental_ready,
                    },
                    OpenPositionPolicy {
                        belief,
                        reverse_revision_threshold_bp: plans.policy().reverse_revision_threshold_bp,
                        chain_params: &self.chain_params,
                        style: host.belief_style(),
                        phase_continuous: host.phase_continuous(),
                        trading_day,
                        lot,
                        max_holdable_shares: host.max_holdable_shares(code),
                    },
                    |direction, confidence_bp, horizon_trading_days| {
                        host.initial_urgency(direction, confidence_bp, horizon_trading_days)
                    },
                );
                if let Some(open) = open {
                    actions.push(PlanLifecycleAction::Create { open });
                }
            }
        }
        actions
    }
}

#[cfg(test)]
mod reentry_cooldown_tests {
    use super::*;
    use crate::experience::{ExitRecord, ExperienceMoment};
    use crate::plans::SignalScore;
    use crate::strategy::{derive_analysis_profile, BeliefChainParams, InstitutionStyle, StrategyProfile};

    #[test]
    fn institution_post_exit_reentry_cooldown_blocks_immediate_rebuy_until_elapsed() {
        let code = StockId(0);
        let account = AccountId(7);
        let profile = StrategyProfile::Institution(InstitutionStyle::ActiveTrader);
        let mut rng = SplitMix64::new(123);
        let analysis = derive_analysis_profile(&profile, account, &mut rng).unwrap();
        let mut belief = BeliefBook::new(account, profile, analysis, &mut rng);
        belief.experience_mut().feedback.exit_records.push(ExitRecord {
            code,
            order_id: Some(99),
            cooldown_until_market_minute: None,
            realized_profit: true,
            moment: ExperienceMoment {
                civil_date: crate::CivilDate::from_iso("2030-01-10").unwrap(),
                market_minute: 1200,
                trading_day: 5,
            },
        });
        let chain_params = BeliefChainParams {
            position_step_bp: 1_500,
            margin: 0.05,
            order_size: 500,
            daily_plan_review: true,
        };
        let try_open = |trading_day: u64| {
            open_position_action(
                OpenPositionAssessment {
                    account,
                    code: &code,
                    price: Money::from_cents(1_000),
                    held_qty: 0,
                    equity: Money::from_cents(10_000_000),
                    score: Some(SignalScore::new(6_000).unwrap()),
                    fundamental_ready: true,
                },
                OpenPositionPolicy {
                    belief: &belief,
                    reverse_revision_threshold_bp: 2_000,
                    chain_params: &chain_params,
                    style: Some(InstitutionStyle::ActiveTrader),
                    phase_continuous: true,
                    trading_day,
                    lot: 100,
                    max_holdable_shares: 100_000,
                },
                |_, _, _| Urgency::Normal,
            )
        };
        // 止盈退出当日（day 5）处于再入场冷却期，禁止立刻重新开仓买入。
        assert!(
            try_open(5).is_none(),
            "机构止盈退出当日应受再入场冷却约束，避免立刻买回拉直线"
        );
        // 冷却期过后恢复允许开仓。
        assert!(
            try_open(7).is_some(),
            "冷却期结束后机构应恢复正常开仓能力"
        );
    }
}
