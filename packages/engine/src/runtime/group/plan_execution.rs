use super::*;

impl GroupState {
    /// D3b 件 4：复审动作施加（session `apply_plan_lifecycle_actions` 的
    /// 组内等价）。既有计划动作 apply 前先 record_review/record_resource_
    /// review——quiet 门控的簿内基线（session 同式：决策核比对 last_review_*
    /// 与本次事实；组内缺失则每拍修订/计划身份漂移，第 9 任定位的共同
    /// 根因）。Terminate/Restructure 的在途子单定向撤单并入 cancels
    /// （session 版 push_termination/push_restructure 执行链的路由面——
    /// 否则子单搁置市场成交到日终）。Create 由开仓循环承载（复审不重复
    /// 创建；session Create 分支的 record+报价前 urgency 复评组内缺——
    /// 首拍复审非 quiet 由 unchanged 吸收，登记差异）。
    pub(super) fn apply_lifecycle_action(
        &mut self,
        action: crate::session::PlanLifecycleAction,
        market: &crate::strategy::MarketView,
        local: LocalIdx,
        account: crate::AccountId,
        information: &crate::information::NpcInformationState,
        cancels: &mut Vec<(LocalIdx, StockIdx, u64)>,
    ) {
        use crate::session::PlanLifecycleAction as A;
        // 既有计划动作先记复审事实（session apply_plan_lifecycle_actions
        // 同式——每个动作独立记录，同一计划的连续动作各自刷新基线）。
        let existing = match &action {
            A::ExecutionState { plan_id, .. }
            | A::Terminate { plan_id, .. }
            | A::Observe { plan_id, .. }
            | A::Revise { plan_id, .. }
            | A::Restructure { plan_id, .. } => Some(*plan_id),
            A::Create { .. } => None,
        };
        let Some(plan_id) = existing else {
            return;
        };
        let trading_day = {
            let code = {
                let plan = self
                    .plan_book
                    .plan(plan_id)
                    .unwrap_or_else(|e| panic!("组内复审动作计划读取失败 {plan_id:?}: {e:?}"));
                *plan.code()
            };
            let Some(trading_day) = self
                .stock_trading_day(code)
                .unwrap_or_else(|error| panic!("复审本股时钟失败：{error}"))
            else {
                return;
            };
            // 复审事实：price=快照行情；acquired=issuer 记录计数
            //（group_review_acquired——session plan_review_facts 同式）。
            let price = market
                .stocks
                .get(&code)
                .map(|v| v.last_price)
                .unwrap_or_else(|| panic!("组内复审缺股 {code:?} 行情"));
            let idx = code.0 as usize;
            let acquired = group_review_acquired(
                self.current_company_facts()
                    .expect("组内复审需要 current CompanyReadFacts"),
                information,
                &code,
            );
            let resources = {
                let acct = &self.accounts[local as usize];
                crate::plans::ReviewResources {
                    cash: crate::money::Money::from_cents(acct.cash),
                    // 组内所有权模型：现金已扣在途（chain_quote_children
                    // frozen=ZERO 同式——保守预算，登记差异）。
                    frozen_cash: crate::money::Money::ZERO,
                    held_qty: account_held_qty(acct, idx),
                    t1_locked: acct.frozen_today.get(idx).copied().unwrap_or(0),
                }
            };
            self.save_plan_book_undo();
            self.plan_book
                .record_review(plan_id, trading_day, price, acquired)
                .unwrap_or_else(|e| panic!("组内复审事实记录失败 {plan_id:?}: {e:?}"));
            self.plan_book
                .record_resource_review(plan_id, resources)
                .unwrap_or_else(|e| panic!("组内复审资源记录失败 {plan_id:?}: {e:?}"));
            trading_day
        };
        match action {
            A::ExecutionState { plan_id, event } => {
                self.save_plan_book_undo();
                self.plan_book
                    .apply(plan_id, event)
                    .unwrap_or_else(|e| panic!("组内复审执行态失败 {plan_id:?}: {e:?}"));
            }
            A::Revise { plan_id, revision } => {
                self.save_plan_book_undo();
                self.plan_book
                    .apply(plan_id, crate::plans::PlanEvent::Revised { revision })
                    .unwrap_or_else(|e| panic!("组内复审修订失败 {plan_id:?}: {e:?}"));
            }
            A::Observe {
                plan_id,
                trading_day,
            } => {
                self.save_plan_book_undo();
                self.plan_book
                    .apply(
                        plan_id,
                        crate::plans::PlanEvent::ObservedNoChange { trading_day },
                    )
                    .unwrap_or_else(|e| panic!("组内复审观察失败 {plan_id:?}: {e:?}"));
            }
            A::Terminate {
                plan_id,
                code,
                child_order_id,
                reason,
                trading_day,
                ..
            } => {
                // 在途子单先真实撤销（票留待 Closed 实体释放——件 3 的
                // release 路径同源；簿侧腿引用同拍释放——session 执行链
                // 的撤单即清语义，Closed 落账的 release 幂等跳过）。
                if let Some(order_id) = child_order_id {
                    cancels.push((local, code.0 as StockIdx, desk_order_serial(order_id.0)));
                    // 幂等（Ok(false)=Closed 落账先行清理）容忍；Err（非法
                    // 迁移）显式失败——铁律二。
                    let released = self.plan_book.record_child_released(
                        account,
                        &code,
                        order_id,
                        trading_day,
                        true,
                    );
                    if let Err(error) = released {
                        panic!("组内复审终止腿释放失败 {plan_id:?}: {error:?}");
                    }
                }
                self.save_plan_book_undo();
                self.plan_book
                    .apply(
                        plan_id,
                        crate::plans::PlanEvent::Terminated {
                            reason,
                            trading_day,
                        },
                    )
                    .unwrap_or_else(|e| panic!("组内复审终止失败 {plan_id:?}: {e:?}"));
            }
            A::Restructure {
                plan_id,
                code,
                child_order_id,
                revision,
                ..
            } => {
                // 重构同撤（session push_restructure：终止/反向/超额时
                // 先撤在途子单再 apply 修订——生命周期约束，决策核注记；
                // 同向 Forward 修订不清腿，簿侧腿引用随撤单同拍释放——
                // session 执行链语义，Closed 落账的 release 幂等跳过）。
                if let Some(order_id) = child_order_id {
                    cancels.push((local, code.0 as StockIdx, desk_order_serial(order_id.0)));
                    // 幂等（Ok(false)=Closed 落账先行清理）容忍；Err（非法
                    // 迁移）显式失败——铁律二。
                    let released = self.plan_book.record_child_released(
                        account,
                        &code,
                        order_id,
                        trading_day,
                        true,
                    );
                    if let Err(error) = released {
                        panic!("组内复审重构腿释放失败 {plan_id:?}: {error:?}");
                    }
                }
                self.save_plan_book_undo();
                self.plan_book
                    .apply(plan_id, crate::plans::PlanEvent::Revised { revision })
                    .unwrap_or_else(|e| panic!("组内复审重构失败 {plan_id:?}: {e:?}"));
            }
            A::Create { .. } => {
                // 开仓由开仓循环承载（无计划分支）——复审不重复 Create。
            }
        }
    }

    /// Sol 整改 1：簿变更前的可逆快照（本 tick 首次变更保存；后续复用）。
    pub(super) fn save_plan_book_undo(&mut self) {
        // ⑤b：真变置 dirty（门外——同拍多次写幂等无害；全部业务写点
        // 的统一前奏=置位完备性由写点纪律保证，见字段注释）。
        self.plan_book_dirty = true;
        if !self.plan_undo_saved {
            self.push_undo(GroupUndo::PlanBook {
                prev: Box::new(self.plan_book.clone()),
            });
            self.plan_undo_saved = true;
        }
    }

    /// D3a-3 件4b：账户级首子单报价（预算+报价 → SubmitLimit →
    /// PendingOp 并入 run_round 扣除路径）。既有在途子单的计划跳过
    /// （remaining 校验/成交推进=D3a-3 后半）。
    ///
    /// 登记差异（D3b 统一收口）：首子单的 urgency 输入=创建时 initial
    /// （session 版报价前重估——含风险观察/behavior 的完整面提取随 D3b
    /// urgency 域）；pause=Unavailable（无暂停判定）。frozen_cash=0
    /// （组内所有权模型：现金已扣在途——保守预算）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn chain_quote_children(
        &mut self,
        local: LocalIdx,
        account: crate::AccountId,
        projection: &std::sync::Arc<crate::runtime::world::RootProjection>,
        personal: &crate::session::PlanPersonalState,
        snapshot: &std::sync::Arc<TickSnapshot>,
        market: &crate::strategy::MarketView,
        existing_before: &[crate::plans::PlanId],
    ) -> Result<crate::runtime::type_aliases::GroupPlanOperations, RuntimeError> {
        let group = self.group;
        let mut ops = Vec::new();
        // D3b 件 3：定向撤单目标（local, stock, desk serial）——
        // QuoteAction::Cancel 的路由产物（票留待 Closed 实体释放——
        // identity 匹配路径已有）。
        let mut cancels: Vec<(LocalIdx, StockIdx, u64)> = Vec::new();
        // D3b 件 3：撤买终止目标（循环外 apply——借用隔离）。
        let mut withdrawals: Vec<crate::plans::PlanId> = Vec::new();
        let is_continuous = snapshot.calendar.phase_before() == crate::TradingPhase::Continuous;
        let plan_ids = self.plan_book.active_investor_plan_ids_for_account(account);
        if plan_ids.is_empty() {
            return Ok((ops, cancels));
        }
        let Some(group_account) = self.accounts.get(local as usize) else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} belief 位 {local} 账户缺失"),
            });
        };
        // P0 缺陷修复：`chain_params` 为全局名册序——裸 local 会静默取到
        // 组 0 的链参数（不 panic，仅报价参数错——比账户簿缺键更隐蔽）。
        let (params, _style) =
            roster_chain_params(&projection.chain_params, self.roster_offset, local as usize)
                .unwrap_or_else(|| panic!("组 {group} belief 位 {local} 缺链参数投影"));
        // Sol 整改 3：预算现金=可用（已扣在途 purse——所有权口径；frozen
        // 单独为 0 防重复扣，裁决登记）。Sol 整改 3b：existing=本轮开仓
        // 前集合（此前从全部 active 构造——新计划全成 ExistingPlan，
        // NewOpportunity 不可达）。
        let cash = crate::money::Money::from_cents(group_account.cash);
        let existing: std::collections::BTreeSet<crate::plans::PlanId> =
            existing_before.iter().copied().collect();
        // 软预算请求（与 session prepare_classified_plan_quotes 同源纯
        // 函数：买入按涨停预留、卖出按可卖量收敛）。
        let mut requests = Vec::new();
        for &plan_id in &plan_ids {
            let plan = self
                .plan_book
                .plan(plan_id)
                .unwrap_or_else(|error| panic!("组内计划读取失败 {plan_id:?}: {error}"));
            if snapshot
                .calendar
                .before_projection()
                .stock(*plan.code())
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: error.to_string(),
                })?
                .date_session_ordinal()
                .is_none()
            {
                continue;
            }
            // D3b 件 3：Paused 计划放行到报价决策（共享 decide_plan_quote
            // 的暂停分支产出 Cancel——定向撤单路由）；terminal 跳过。
            // 在途票跳过仅对 Active（防重复挂单）——Paused+在途恰是
            // Cancel 的触发形态，不得跳过。
            if matches!(
                plan.status(),
                crate::plans::PlanStatus::Completed | crate::plans::PlanStatus::Terminated { .. }
            ) || (matches!(plan.status(), crate::plans::PlanStatus::Active)
                && self.child_in_flight.contains_key(&(account, *plan.code())))
            {
                continue;
            }
            let Some(remaining) = plan.remaining_share_qty() else {
                continue;
            };
            let code = plan.code();
            let stock_idx = code.0 as usize;
            let view = snapshot
                .stocks
                .get(stock_idx)
                .unwrap_or_else(|| panic!("组内报价缺股 {code:?} 公共态"));
            let max_order_qty = projection
                .max_order_qty_limit
                .get(code)
                .copied()
                .unwrap_or(0);
            let request = match plan.direction() {
                crate::orderbook::Side::Buy => {
                    // 涨停价预留（session 用 market.up_stop()——公共态
                    // daily_upper_limit 同值）。
                    let reservation_price =
                        crate::money::Money::from_cents(view.daily_upper_limit.max(1));
                    crate::session::buy_allocation_request(
                        &self.config,
                        plan_id,
                        *code,
                        plan.confidence_bp(),
                        reservation_price,
                        remaining,
                        u64::from(params.order_size),
                        plan.urgency(),
                        self.config.lot_size,
                        max_order_qty,
                    )
                }
                crate::orderbook::Side::Sell => {
                    let sellable = group_account.sellable(stock_idx as StockIdx);
                    let qty = crate::session::next_routable_sell_qty_for_urgency(
                        remaining,
                        sellable,
                        u64::from(params.order_size),
                        plan.urgency(),
                        self.config.lot_size,
                        max_order_qty,
                    );
                    qty.map(|qty| crate::plans::AllocationRequest {
                        plan_id,
                        code: *code,
                        side: crate::orderbook::Side::Sell,
                        class: crate::plans::AllocationClass::RiskReduction,
                        confidence_bp: plan.confidence_bp(),
                        requested_cash: crate::money::Money::ZERO,
                        fee_reserve: crate::money::Money::ZERO,
                        requested_sell_qty: qty,
                        sellable_qty: sellable,
                        experience: crate::plans::AllocationExperience::default(),
                    })
                }
            };
            if let Some(mut request) = request {
                // 分类（预算优先级）：卖出=减仓优先；买入=既有计划/新机会。
                request.class = if request.side == crate::orderbook::Side::Sell {
                    crate::plans::AllocationClass::RiskReduction
                } else if existing.contains(&request.plan_id) {
                    crate::plans::AllocationClass::ExistingPlan
                } else {
                    crate::plans::AllocationClass::NewOpportunity
                };
                requests.push(request);
            }
        }
        let grants = if requests.is_empty() {
            None
        } else {
            Some(
                crate::plans::allocate_child_quote_budgets(
                    &crate::plans::AllocationFunds {
                        cash,
                        frozen_cash: crate::money::Money::ZERO,
                    },
                    &requests,
                    self.config.commission_min,
                )
                .unwrap_or_else(|error| panic!("组内预算分配失败 {account:?}: {error}")),
            )
        };
        #[cfg(feature = "simulation-diagnostics")]
        if let Some(allocation) = &grants {
            self.quote_causal_budget = Some(crate::diagnostics::causal::CausalFactKind::Budget {
                account,
                available_cents: allocation.available_cash.cents(),
                allocated_cents: allocation
                    .grants
                    .iter()
                    .map(|grant| grant.allocated_cash.cents())
                    .collect(),
            });
            self.quote_trace_constraints
                .extend(allocation.grants.iter().filter_map(|grant| {
                    grant
                        .constraint
                        .map(|constraint| format!("{:?}: {constraint:?}", grant.plan_id))
                }));
        }
        // 逐计划报价（共享 decide_plan_quote——与 session 版同一函数）。
        let mut submits: Vec<(
            crate::plans::PlanId,
            crate::StockId,
            StockIdx,
            crate::orderbook::Side,
            crate::money::Money,
            u64,
        )> = Vec::new();
        for &plan_id in &plan_ids {
            let plan = self
                .plan_book
                .plan(plan_id)
                .unwrap_or_else(|error| panic!("组内计划读取失败 {plan_id:?}: {error}"));
            let Some(stock_day) = snapshot
                .calendar
                .before_projection()
                .stock(*plan.code())
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: error.to_string(),
                })?
                .date_session_ordinal()
            else {
                continue;
            };
            // D3b 件 3：Paused 计划放行到报价决策（共享 decide_plan_quote
            // 的暂停分支产出 Cancel——定向撤单路由）；terminal 跳过。
            // 在途票跳过仅对 Active（防重复挂单）——Paused+在途恰是
            // Cancel 的触发形态，不得跳过。
            if matches!(
                plan.status(),
                crate::plans::PlanStatus::Completed | crate::plans::PlanStatus::Terminated { .. }
            ) || (matches!(plan.status(), crate::plans::PlanStatus::Active)
                && self.child_in_flight.contains_key(&(account, *plan.code())))
            {
                continue;
            }
            let Some(remaining) = plan.remaining_share_qty() else {
                continue;
            };
            // D3b 件 3：暂停/撤买前置分支（session generate_next_plan_quote
            // 头段的组内等价——共享 decide_plan_quote 不含该面）：Paused
            // 或（买方向且非反手信号 ≤0）→ Cancel/Keep/Wait + 撤买终止。
            // 位置在预算查找**之前**（撤单不是下单——不依赖软预算分配；
            // Sell 计划 sellable 不足时无 grant，暂停撤单不得被预算挡住，
            // session 头段同序）。
            let code = plan.code();
            {
                let reversing_to_sell = plan.direction() == Side::Buy
                    && plan.opinion().signal_score_bp
                        <= -(plan_book_policy_reverse_threshold(self));
                let withdraw = plan.direction() == Side::Buy
                    && plan.opinion().signal_score_bp <= 0
                    && !reversing_to_sell;
                let paused = matches!(plan.status(), crate::plans::PlanStatus::Paused { .. });
                if paused || withdraw {
                    match plan.active_child_order_id() {
                        // 不可撤时沿用复审的等待决定，保留子单身份以接收后续成交。
                        Some(_) if !is_continuous => continue,
                        Some(order_id) => {
                            let serial = desk_order_serial(order_id.0);
                            cancels.push((local, code.0 as StockIdx, serial));
                        }
                        None => {}
                    }
                    if withdraw {
                        // 撤买终止（session 的 Terminate 动作组内等价）——
                        // 借用冲突，收集后循环外 apply。
                        withdrawals.push(plan_id);
                    }
                    continue;
                }
            }
            let Some(grant) = grants
                .as_ref()
                .and_then(|result| result.grants.iter().find(|g| g.plan_id == plan_id))
                .cloned()
            else {
                continue;
            };
            let code = plan.code();
            let stock_idx = code.0 as usize;
            let view = snapshot
                .stocks
                .get(stock_idx)
                .unwrap_or_else(|| panic!("组内报价缺股 {code:?} 公共态"));
            let per_share = personal
                .belief
                .entry(code)
                .and_then(|entry| match &entry.valuation {
                    crate::strategy::ValuationOutcome::Available { per_share, .. } => {
                        Some(*per_share)
                    }
                    crate::strategy::ValuationOutcome::Unavailable { .. } => None,
                });
            let max_order_qty = projection
                .max_order_qty_limit
                .get(code)
                .copied()
                .unwrap_or(0);
            // 机构大资金出货时严格受盘口买方深度约束：单笔卖单不超过买方前五档总挂单量的 25%
            // （买盘为空时收缩为 1/8 小单温和挂卖），避免单笔大单砸穿盘口产生脉冲。
            let effective_order_size = if plan.direction() == Side::Sell && is_continuous {
                let bid_depth: u64 = view.depth_bids.iter().map(|(_, qty)| *qty).sum();
                let lot = u64::from(self.config.lot_size);
                let cap = if bid_depth > 0 {
                    (bid_depth / 4).max(lot)
                } else {
                    (u64::from(params.order_size) / 8).max(lot)
                };
                u64::from(params.order_size).min(cap)
            } else {
                u64::from(params.order_size)
            };
            // TradingPlan 保存紧迫级别。报价时依本股时钟和本人的当前风险区分
            // 临期与风险减仓，风险优先级与 assess_urgency 一致。
            let deadline_only = plan.urgency() == crate::plans::Urgency::Urgent
                && plan.horizon_trading_days() > 1
                && plan.last_valid_trading_day().checked_sub(stock_day).is_some_and(|left| {
                    left <= u64::from(projection.urgency_policy.urgent_remaining_trading_days)
                })
                && !(plan.direction() == Side::Sell && matches!(
                    group_reduction_risk_at_view(
                        group_account, &personal.belief, market, plan, &projection.urgency_policy,
                    ),
                    crate::plans::urgency::risk::RiskUrgencyAssessment::Assessed {
                        reason: crate::plans::UrgencyReason::RiskReductionDrawdown,
                        ..
                    }
                ));
            let decision = crate::session::decide_plan_quote(crate::session::PlanQuoteInputs {
                account,
                plan,
                price: crate::money::Money::from_cents(view.observation_price()),
                best_bid: view.best_bid.map(crate::money::Money::from_cents),
                best_ask: view.best_ask.map(crate::money::Money::from_cents),
                phase: snapshot.calendar.phase_before(),
                band_up: crate::money::Money::from_cents(view.daily_upper_limit.max(1)),
                band_down: crate::money::Money::from_cents(view.min_sell_price.max(1)),
                legal_bound: match plan.direction() {
                    crate::orderbook::Side::Buy => {
                        crate::money::Money::from_cents(view.max_buy_price.max(1))
                    }
                    crate::orderbook::Side::Sell => {
                        crate::money::Money::from_cents(view.min_sell_price.max(1))
                    }
                },
                // 价格笼子：与 session 同判（连续相位 ∧ config 开启）——
                // decide_quote 的笼子分支（chase 限制）需要信号（复核
                // 发现收口：legal_bound 已含交集但信号不得丢）。
                apply_price_cage: is_continuous && self.config.price_cage_enabled,
                per_share: per_share.as_ref(),
                urgency: plan.urgency(),
                deadline_only,
                pause: crate::plans::PauseAssessment::Unavailable {
                    reason: "group first-child quote keeps the initial urgency (D3b
 收口:报价前重估含风险观察/behavior)"
                        .to_owned(),
                },
                remaining,
                order_size: effective_order_size,
                lot: self.config.lot_size,
                max_order_qty,
                sellable: group_account.sellable(stock_idx as StockIdx),
                active_child: None,
                cancellable_now: is_continuous,
                tick_size: crate::money::Money::from_cents(
                    projection.tick_size_cents.get(code).copied().unwrap_or(1),
                ),
                allocation_cash: grant.allocated_cash,
                config: &self.config,
            });
            let Some(decision) = decision else {
                continue;
            };
            #[cfg(feature = "simulation-diagnostics")]
            if matches!(
                decision.reason,
                crate::plans::quote_policy::QuoteReason::InsufficientBudget
                    | crate::plans::quote_policy::QuoteReason::NoLegalPriceWithinProtection
                    | crate::plans::quote_policy::QuoteReason::PauseRequested
                    | crate::plans::quote_policy::QuoteReason::PendingReconsideration
            ) {
                self.quote_trace_constraints
                    .push(format!("{plan_id:?}: {:?}", decision.reason));
            }
            match decision.action {
                crate::plans::QuoteAction::Submit { price, qty } => {
                    // 保护价生效后仍可按真实买一卖出，才按该档容量重新拆分普通子单。
                    // 被动挂单、风险减仓和首档与买一不符的快照都沿用原数量。
                    let qty = match view.depth_bids.first() {
                        Some(&(bid, depth))
                            if is_continuous
                                && plan.direction() == Side::Sell
                                && plan.urgency() == crate::plans::Urgency::Normal
                                && view.best_bid == Some(bid)
                                && price.cents() == bid
                                && depth < effective_order_size =>
                        {
                            let lot = self.config.lot_size;
                            let Some(reduced) = crate::session::next_routable_sell_qty_for_urgency(
                                remaining,
                                group_account.sellable(stock_idx as StockIdx),
                                depth.max(u64::from(lot)),
                                plan.urgency(),
                                lot,
                                max_order_qty,
                            ) else {
                                continue;
                            };
                            reduced
                        }
                        _ => qty,
                    };
                    if qty == 0 {
                        continue;
                    }
                    // 只撤与目标限价冲突的本人委托。等真实终结，后续观察再核价和分配资金。
                    if is_continuous {
                        let stock = stock_idx as StockIdx;
                        let before = cancels.len();
                        cancels.extend(self.crossing(local, stock, plan.direction(), price.cents())
                            .map(|serial| (local, stock, serial)));
                        if cancels.len() != before {
                            continue;
                        }
                    }
                    submits.push((
                        plan_id,
                        *code,
                        stock_idx as StockIdx,
                        plan.direction(),
                        price,
                        qty,
                    ));
                }
                crate::plans::QuoteAction::Cancel { order_id } => {
                    // D3b 件 3：定向撤单路由（OrderRef 合成逆——serial=
                    // 低 48 位；票保留至 Closed 释放）。
                    let serial = desk_order_serial(order_id.0);
                    cancels.push((local, stock_idx as StockIdx, serial));
                }
                _ => {}
            }
        }
        // D3b 件 3：撤买终止（session Terminate 动作的组内等价——
        // 撤信号 ≤0 的买计划终止；子单 Cancel 已入 cancels）。
        for plan_id in withdrawals {
            self.save_plan_book_undo();
            let stock_day = self
                .stock_trading_day(*self.plan_book.plan(plan_id).expect("撤买计划存在").code())?
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: "closed 计划不可终止".to_owned(),
                })?;
            self.plan_book
                .apply(
                    plan_id,
                    crate::plans::PlanEvent::Terminated {
                        reason: crate::plans::TerminationReason::Cancelled,
                        trading_day: stock_day,
                    },
                )
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: format!("本股撤买计划终止失败：{error}"),
                })?;
        }
        // 执行腿登记（借用外——D3a-3：挂出即登记，execution 腿在=后续轮
        // 报价跳过——同计划不重复挂子单；remaining 校验/成交推进见
        // apply_staging 的 fills 段）。expires 近似=当日市场分钟上限
        //（挂单 TTL 域登记——撤销/到期释放的腿清理随撤销路径补）。
        for (plan_id, code, stock, side, price, qty) in submits {
            let prev = self.child_in_flight.insert(
                (account, code),
                ChildTicket {
                    qty,
                    side,
                    price: price.cents(),
                    order_id: None,
                    // Sol 二审修复集 2/四审修复 1：实时余量/desk 扣减起步值。
                    remaining: qty,
                    charged_cents: 0,
                    repurchase: None,
                },
            );
            // 在途卖余量镜像由 run_round 挂出臂统一维护（Sol 五审：
            // 计划链子单与外部/retail 单同口径——此处再加会双计）。
            // 防御：同键重复置入=上游跳过条件失效（显式失败，铁律二）。
            assert!(
                prev.is_none(),
                "组内子单在途票重复置入：{account:?} {code:?}"
            );
            self.push_undo(GroupUndo::ChildInFlight {
                account,
                code,
                prev: None,
            });
            // Sol 整改 1：簿快照覆盖全部簿变更（install/record 亦然）。
            self.save_plan_book_undo();
            self.plan_book
                .install_execution(
                    plan_id,
                    qty,
                    price,
                    snapshot
                        .calendar
                        .before_projection()
                        .stock(code)
                        .map_err(|error| RuntimeError::ProtocolInvariant {
                            detail: error.to_string(),
                        })?
                        .current_date_first_minute_key()
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: "closed 计划不可建立 execution leg".to_owned(),
                        })?
                        .checked_add(u64::from(crate::observation::GAME_INTRADAY_MINUTES_PER_DAY))
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: "execution leg 本股分钟日界溢出".to_owned(),
                        })?,
                )
                .unwrap_or_else(|error| panic!("组内执行腿登记失败 {account:?} {code:?}: {error}"));
            ops.push((
                plan_id,
                crate::runtime::decision::PendingOp {
                    local,
                    stock,
                    side,
                    routed: RoutedPrice::Fixed(price.cents()),
                    purse_reference: price.cents(),
                    qty,
                },
            ));
        }
        Ok((ops, cancels))
    }
}
