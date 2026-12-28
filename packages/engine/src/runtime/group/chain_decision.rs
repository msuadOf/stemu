use super::*;

impl GroupState {
    /// D3a-3：单 belief 位的决策链一轮（observe 直调 → 组态写回 →
    /// Lifecycle 开仓消费 → 首子单报价）。`write_back=false` 为读面模式
    /// （EchoOpenDerivation——纯观察：组态/簿不演进、无 undo、幂等）；
    /// 生产路径（run_round due 分流）`write_back=true`（个人态与簿创建
    /// 均入可逆日志——Abort 恢复，对齐 session 版"个人候选私有、失败
    /// 不 install"的失败原子性）。
    pub(super) fn run_chain_decision(
        &mut self,
        local: LocalIdx,
        tick: u64,
        write_back: bool,
        information_anchors: Arc<
            std::collections::BTreeMap<
                crate::StockId,
                crate::observation::information_clock::InformationTradingAnchor,
            >,
        >,
    ) -> Result<crate::runtime::type_aliases::OpenDerivationPlanResult, RuntimeError> {
        let group = self.group;
        let company_facts = Arc::clone(self.current_company_facts()?);
        let (projection, snapshot) = match (self.root_projection.clone(), self.snapshot.clone()) {
            (Some(p), Some(s)) => (p, s),
            _ => {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "组 {group} belief 位 {local} 决策链缺投影/快照（无会话来源或未跑 tick）"
                    ),
                })
            }
        };
        let Some(&account) = projection
            .account_ids
            .get(self.roster_offset + local as usize)
        else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} belief 位 {local} 无名册 AccountId"),
            });
        };
        let Some(snap) = self.belief_states.get(local as usize).cloned().flatten() else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} 位 {local} 缺信念个人态"),
            });
        };
        let context = build_root_read_context(
            &self.accounts,
            local as usize,
            account,
            &company_facts,
            &self.library,
            &self.plan_book,
            snapshot.tick,
            self.ticks_per_day,
            &snapshot,
            information_anchors,
        );
        let observation = build_chain_observation(
            &self.observation_inputs,
            &snapshot,
            self.ticks_per_day,
            projection.auction_ticks,
            projection.closing_auction_ticks,
            &self.library,
            &company_facts,
        );
        let personal = crate::session::PlanPersonalState {
            attention: snap.attention.clone(),
            watchlist: snap.watchlist.clone(),
            price_memory: snap.price_memory.clone(),
            history_reads: snap.history_reads.clone(),
            information: snap.information.clone(),
            belief: snap.belief.clone(),
        };
        let personal_in = personal.clone();
        #[cfg(feature = "simulation-diagnostics")]
        let trace_before =
            write_back.then(|| crate::session::plan_trace_states(account, &self.plan_book));
        let (_account, out, operations, mut _diagnostics) =
            crate::session::InstitutionDecisionRoot::new(account, personal)
                .observe(&context, &observation);
        let assessments_map = operations
            .lifecycle_assessments()
            .into_iter()
            .find(|(owner, _)| *owner == account)
            .map(|(_, by_code)| by_code)
            .unwrap_or_default();
        #[cfg(test)]
        let mut assessments_map = assessments_map;
        // D3b 件 4 fixture 通道：注入候选替代 observe 产物（复审块+开仓
        // 循环同源——chain_restructure 测试的 drive_once 等价面；一次
        // 消费即清，注入不跨拍）。
        #[cfg(test)]
        {
            let injected: Vec<_> = self
                .injected_assessments
                .iter()
                .position(|(owner, _)| *owner == account)
                .map(|idx| self.injected_assessments.remove(idx))
                .into_iter()
                .collect();
            if let Some((_, injected_map)) = injected.into_iter().next() {
                assessments_map = injected_map;
            }
        }
        let assessments: Vec<_> = assessments_map
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        // P0 缺陷修复：`chain_params` 为全局名册序（与 account_ids 同式），
        // 裸 local 会静默取到组 0 的链参数（不 panic——比账户簿缺键更隐蔽）。
        let (params, style) =
            roster_chain_params(&projection.chain_params, self.roster_offset, local as usize)
                .unwrap_or_else(|| panic!("组 {group} belief 位 {local} 缺链参数投影"));
        // D3b 件 4：复审消费（session Lifecycle operation 等价——observe
        // 之后、开仓循环之前；record_review/quiet 门控在 apply_lifecycle_
        // action 内——每动作前记录簿内基线）。读面（write_back=false）不
        // 消费复审（纯观察——EchoOpenDerivation 同式幂等承诺）。
        let mut review_cancels: Vec<(LocalIdx, StockIdx, u64)> = Vec::new();
        // 复审/开仓后复评共用输入（交易日/分钟收盘预转换/复审时刻——
        // 组装一次；分钟转换与 build_observations 同式 c.max(1)，时刻与
        // RootReadContext 共用 market_minute_at——字段不得分叉）。
        let trading_day = snapshot
            .calendar
            .before_projection()
            .completed_shared_session_count();
        let minutes_by_code: std::collections::BTreeMap<
            crate::StockId,
            Vec<crate::observation::MarketMinuteClose>,
        > = self
            .observation_inputs
            .iter()
            .enumerate()
            .filter(|(idx, _)| assessments_map.contains_key(&crate::StockId(*idx as u32)))
            .map(|(idx, inputs)| {
                (
                    crate::StockId(idx as u32),
                    inputs
                        .minutes(snapshot.stocks.get(idx))
                        .iter()
                        .map(|&(minute, c)| crate::observation::MarketMinuteClose {
                            absolute_trading_minute: minute,
                            close: crate::money::Money::from_cents(c.max(1)),
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let moment = crate::experience::ExperienceMoment {
            civil_date: snapshot.civil_date,
            market_minute: snapshot
                .calendar
                .before_projection()
                .completed_shared_minute_count(),
            trading_day,
        };
        #[cfg(test)]
        let mut lifecycle_actions_for_test = Vec::new();
        if write_back {
            let group_account = self
                .accounts
                .get(local as usize)
                .unwrap_or_else(|| panic!("组 {group} 复审位 {local} 账户缺失"));
            // 复审持仓与风险观察同源：账户级 `pending_sell_qty` 覆盖全部
            // 在途卖单，否则满仓在途卖时 held=0 会误算目标差额。
            let held_by_code: std::collections::BTreeMap<crate::StockId, u64> = group_account
                .shares
                .iter()
                .enumerate()
                .map(|(idx, &qty)| {
                    let total = qty
                        .checked_add(group_account.pending_sell_qty[idx])
                        .unwrap_or_else(|| panic!("复审持仓与在途卖余量合计溢出：stock={idx}"));
                    (crate::StockId(idx as u32), total)
                })
                .collect();
            let equity = equity_cents_with_pending(group_account, &observation.market);
            // equity<=0 不复审（session PlanLifecycleReview::capture 同式
            // 早退——权益耗尽的账户无修订面）。
            if equity.cents() > 0 {
                let review = crate::session::PlanLifecycleReview {
                    account,
                    market: &observation.market,
                    plans: &self.plan_book,
                    held_by_code,
                    equity,
                    belief: &out.belief,
                    chain_params: params,
                    stock_days: snapshot
                        .calendar
                        .before_projection()
                        .stocks()
                        .iter()
                        .map(|(&code, clock)| (code, clock.date_session_ordinal()))
                        .collect(),
                    lot: self.config.lot_size,
                };
                let host = GroupReviewHost {
                    state: &*self,
                    local,
                    _account: account,
                    market: observation.market.clone(),
                    // 复审时点面：observe 输出（assessments/behavior/acquired
                    // 同源——belief_states 是 observe 前旧态）。
                    belief: &out.belief,
                    information: &out.information,
                    // 开仓后复评共用同一份预转换（host 拥有副本——分离
                    // 字段借用下的生命周期独立）。
                    minutes_by_code: minutes_by_code.clone(),
                    moment,
                };
                let actions = review.collect(&host, &assessments_map);
                for action in actions {
                    #[cfg(test)]
                    let observed = {
                        use crate::session::PlanLifecycleAction as A;
                        match &action {
                            A::Observe {
                                plan_id,
                                trading_day,
                            } => Some(("Observe", *plan_id, *trading_day)),
                            A::Revise { plan_id, revision } => {
                                Some(("Revise", *plan_id, revision.trading_day))
                            }
                            A::Restructure {
                                plan_id, revision, ..
                            } => Some(("Restructure", *plan_id, revision.trading_day)),
                            A::Terminate {
                                plan_id,
                                trading_day,
                                ..
                            } => Some(("Terminate", *plan_id, *trading_day)),
                            A::ExecutionState { plan_id, event } => match event {
                                crate::plans::PlanEvent::Paused { trading_day, .. } => {
                                    Some(("ExecutionState::Paused", *plan_id, *trading_day))
                                }
                                crate::plans::PlanEvent::Resumed { trading_day, .. } => {
                                    Some(("ExecutionState::Resumed", *plan_id, *trading_day))
                                }
                                _ => panic!(
                                    "真实 collector 的 ExecutionState 必须是 Paused 或 Resumed"
                                ),
                            },
                            // 原 consumer 对 Create 早退，由后续开仓循环消费；不能冒已施加动作。
                            A::Create { .. } => None,
                        }
                    };
                    self.apply_lifecycle_action(
                        action,
                        &observation.market,
                        local,
                        account,
                        &out.information,
                        &mut review_cancels,
                    );
                    #[cfg(test)]
                    if let Some((kind, plan_id, event_trading_day)) = observed {
                        let plan = self
                            .plan_book
                            .plan(plan_id)
                            .expect("成功施加的真实动作必须保留计划");
                        let stock = *plan.code();
                        lifecycle_actions_for_test.push(
                            crate::runtime::protocol::PlanLifecycleWitnessForTest {
                                kind,
                                plan_id,
                                stock,
                                event_trading_day,
                                caller_trading_day: self
                                    .stock_trading_day(stock)
                                    .unwrap()
                                    .expect("真实复审动作只来自本股开市"),
                                last_event_after: plan.last_event_trading_day(),
                                review_day_after: plan.review().last_review_trading_day,
                            },
                        );
                    }
                }
            }
        }
        let mut opens: Vec<crate::plans::PlanOpen> = Vec::new();
        // Sol 二审修复集 1：existing=**本轮开仓前**计划集合——采集点必须
        // 在开仓循环之前（此前在循环之后采集：同轮新开的计划全被归入
        // existing → 预算分类全成 ExistingPlan，NewOpportunity 不可达）。
        let existing_before: Vec<crate::plans::PlanId> =
            self.plan_book.active_investor_plan_ids_for_account(account);
        // Sol 整改 1：读面（write_back=false）不消费开仓——纯观察（此前
        // 仅跳过 undo 快照仍 create，第二次读取因 active 分流产生不同
        // 结果——违反只读/幂等承诺，红证 solmid_echo_* 显红）。
        let consume_open = write_back;
        for (code, assessment) in &assessments {
            let Some(trading_day) = snapshot
                .calendar
                .before_projection()
                .stock(*code)
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: error.to_string(),
                })?
                .date_session_ordinal()
            else {
                continue;
            };
            if !consume_open || self.plan_book.active_entry(account, code).is_some() {
                continue;
            }
            let Some(group_account) = self.accounts.get(local as usize) else {
                continue;
            };
            // Sol 整改 3：开仓消费的持仓/权益读面含在途（挂单期间目标
            // 量与权益观察不因所有权转移缩水——qty 口径差收口）。
            let held_qty = account_held_qty(group_account, code.0 as usize);
            let price = observation
                .market
                .stocks
                .get(code)
                .map(|view| view.last_price)
                .unwrap_or_else(|| panic!("组内开仓消费缺股 {code:?} 市场视图"));
            let score = match assessment {
                crate::plans::CandidateAssessment::Scored { score, .. } => Some(*score),
                crate::plans::CandidateAssessment::InsufficientInformation { .. } => None,
            };
            let weights = out.belief.analysis().weights();
            let fundamental_ready = weights.fundamental_bp() == 0
                || out.belief.entry(code).is_some_and(|entry| {
                    matches!(
                        entry.valuation,
                        crate::strategy::ValuationOutcome::Available { .. }
                    )
                });
            let open = crate::session::open_position_action(
                crate::session::OpenPositionAssessment {
                    account,
                    code,
                    price,
                    held_qty,
                    equity: equity_cents_with_pending(group_account, &observation.market),
                    score,
                    fundamental_ready,
                },
                crate::session::OpenPositionPolicy {
                    belief: &out.belief,
                    reverse_revision_threshold_bp: self
                        .plan_book
                        .policy()
                        .reverse_revision_threshold_bp,
                    chain_params: &params,
                    style,
                    phase_continuous: snapshot.calendar.phase_before()
                        == crate::TradingPhase::Continuous,
                    // Sol 终审四审 A2：开仓复审 trading_day 同 (tick−1)/tpd 基准。
                    trading_day,
                    lot: self.config.lot_size,
                    max_holdable_shares: group_max_holdable_shares(&company_facts, code),
                },
                |direction, confidence_bp, horizon| {
                    initial_group_urgency(
                        direction,
                        confidence_bp,
                        horizon,
                        style,
                        &projection.urgency_policy,
                    )
                },
            );
            if let Some(open) = open {
                self.save_plan_book_undo();
                let plan_id = self.plan_book.create(open.clone()).unwrap_or_else(|error| {
                    panic!("组内计划创建失败 {account:?} {code:?}: {error}")
                });
                // D3b 件 4：新建计划复审基线+报价前 urgency 复评（session
                // Create 动作同式：record_review/record_resource_review 后
                // 按 PauseAssessment 判停——组内此前缺失，quiet 首拍无基线）。
                let price = observation
                    .market
                    .stocks
                    .get(code)
                    .map(|v| v.last_price)
                    .unwrap_or_else(|| panic!("组内新计划复审缺股 {code:?} 行情"));
                let idx = code.0 as usize;
                let resources = {
                    let acct = &self.accounts[local as usize];
                    crate::plans::ReviewResources {
                        cash: crate::money::Money::from_cents(acct.cash),
                        frozen_cash: crate::money::Money::ZERO,
                        held_qty: account_held_qty(acct, idx),
                        t1_locked: acct.frozen_today.get(idx).copied().unwrap_or(0),
                    }
                };
                let acquired = group_review_acquired(&company_facts, &out.information, code);
                self.plan_book
                    .record_review(plan_id, trading_day, price, acquired)
                    .unwrap_or_else(|e| panic!("组内新计划复审事实记录失败 {plan_id:?}: {e:?}"));
                self.plan_book
                    .record_resource_review(plan_id, resources)
                    .unwrap_or_else(|e| panic!("组内新计划复审资源记录失败 {plan_id:?}: {e:?}"));
                // 报价前 urgency 复评（session Create 分支同式：分钟路径
                // return + 组内 urgency 面共享函数——判停即 Paused）。
                let minutes = minutes_by_code.get(code).cloned().unwrap_or_default();
                let path = crate::observation::build_price_path_observation(&minutes, &[], None)
                    .unwrap_or_else(|e| panic!("组内新计划价格路径失败 {plan_id:?}: {e:?}"));
                let plan = self
                    .plan_book
                    .plan(plan_id)
                    .unwrap_or_else(|e| panic!("组内新计划读取失败 {plan_id:?}: {e:?}"))
                    .clone();
                let (assessment, _) = group_urgency_at_view(
                    &self
                        .accounts
                        .iter()
                        .map(std::sync::Arc::as_ref)
                        .collect::<Vec<_>>(),
                    &out.belief,
                    &projection,
                    local,
                    &observation.market,
                    &moment,
                    trading_day,
                    &plan,
                    crate::session::ratio_to_bp(path.thirty_minute.return_ratio),
                    crate::session::ratio_to_bp(path.one_minute.return_ratio),
                );
                if let crate::plans::PauseAssessment::PauseAndRequestCancel(reason) =
                    assessment.pause
                {
                    self.save_plan_book_undo();
                    self.plan_book
                        .apply(
                            plan_id,
                            crate::plans::PlanEvent::Paused {
                                reason,
                                trading_day,
                            },
                        )
                        .unwrap_or_else(|e| panic!("组内新计划判停失败 {plan_id:?}: {e:?}"));
                }
                opens.push(open);
            }
        }
        // 首子单报价（D3a-3 件4b——生产路径；读面不算子单）。existing=
        // 本轮开仓前计划集合（Sol 整改 3b：预算新旧分类——采集点在开仓
        // 循环之前，见上方 Sol 二审修复集 1 注记）。
        let (child_ops, chain_cancels) = if write_back {
            #[cfg(feature = "simulation-diagnostics")]
            {
                self.quote_trace_constraints.clear();
                self.quote_causal_budget = None;
            }
            self.chain_quote_children(
                local,
                account,
                &projection,
                &out,
                &snapshot,
                &observation.market,
                &existing_before,
            )?
        } else {
            (Vec::new(), Vec::new())
        };
        // D3b 件 4：复审撤单（Terminate/Restructure 的在途子单）在前、
        // 报价撤单（件 3 前置分支/QuoteAction::Cancel）在后——复审先于
        // 报价执行的同序（session Lifecycle operation → QuotePlans）。
        let mut cancels_out = review_cancels;
        cancels_out.extend(chain_cancels);
        // 组态写回（生产路径：个人态六件入可逆日志后演进）。
        if write_back {
            #[cfg(feature = "simulation-diagnostics")]
            {
                let kind = self
                    .decision
                    .as_ref()
                    .and_then(|(profiles, _)| profiles.get(local as usize))
                    .map(|profile| profile.strategy.kind);
                if snapshot.tick != tick || kind != Some(crate::AccountKind::Inst) {
                    return Err(RuntimeError::ProtocolInvariant {
                        detail: format!("机构 trace kind/snapshot tick 错配：kind={kind:?} snapshot={} tick={tick}", snapshot.tick),
                    });
                }
                let before = trace_before.expect("真实 write_back 已取本账户计划基线");
                let mut ids = self.plan_book.active_investor_plan_ids_for_account(account);
                for plan_id in before.keys() {
                    if !ids.contains(plan_id) {
                        ids.push(*plan_id);
                    }
                }
                let mut causal_facts = _diagnostics.take_runtime_facts();
                if let Some(budget) = self.quote_causal_budget.take() {
                    causal_facts.push(budget);
                }
                let record = _diagnostics.into_runtime_trace(
                    account,
                    tick,
                    &out.belief,
                    ids,
                    Vec::new(),
                    std::mem::take(&mut self.quote_trace_constraints),
                );
                self.round_decision_traces
                    .push(crate::runtime::diagnostics::GroupDecisionTrace {
                        owner: (group, local),
                        choice: crate::runtime::diagnostics::ObservedChoice::Institution,
                        kind: crate::AccountKind::Inst,
                        record: Arc::new(record),
                        causal_facts,
                        plan_before: before,
                    });
            }
            self.push_undo(GroupUndo::Personal {
                local,
                prev: Box::new(snap),
            });
            if let Some(slot) = self.belief_states.get_mut(local as usize) {
                *slot = Some(crate::runtime::world::BeliefParticipantSnapshot {
                    watchlist: out.watchlist.clone(),
                    price_memory: out.price_memory.clone(),
                    information: out.information.clone(),
                    belief: out.belief.clone(),
                    attention: out.attention.clone(),
                    history_reads: out.history_reads.clone(),
                    // 经验行非 observe 产物——保留组内现值（retail 链
                    // 的决策段演进）。
                    retail_experience: slot.as_ref().and_then(|s| s.retail_experience.clone()),
                });
            }
            // P2-1a：chain 位生产写回=dirty（EchoBelief 掩码+驱动器重装面）。
            if let Some(flag) = self.belief_dirty.get_mut(local as usize) {
                *flag = true;
            }
        }
        let _ = tick;
        Ok((
            crate::runtime::world::OpenDerivationRecord {
                #[cfg(test)]
                lifecycle_actions_for_test,
                account,
                personal_in,
                personal_out: out,
                assessments,
                opens,
            },
            child_ops,
            cancels_out,
        ))
    }
}
