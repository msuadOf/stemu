use super::*;

use crate::experience::buy_average::{round_even, SCALE};

impl GroupState {
    fn stored_experience(&self, local: LocalIdx) -> Option<&crate::RetailExperienceState> {
        self.belief_states
            .get(local as usize)
            .and_then(Option::as_ref)
            .and_then(|s| s.retail_experience.as_ref())
    }

    fn buy_basis(
        &self,
        local: LocalIdx,
        stock: StockIdx,
        initial: Option<Money>,
        experience: Option<&crate::RetailExperienceState>,
    ) -> Option<i128> {
        if let Some(value) = self.average_buys.get(&(local, stock)) {
            return *value;
        }
        experience
            .and_then(|e| e.stocks.get(&crate::StockId(u32::from(stock))))
            .and_then(|r| r.buy_basis())
            .or_else(|| initial.filter(|p| p.cents() > 0).map(|p| i128::from(p.cents()) * SCALE))
    }

    // 观察时个人快照已从组内取出，持仓视图和风险输入必须共用正在观察的经历。
    pub(super) fn review_cost(
        &self,
        local: LocalIdx,
        stock: StockIdx,
        qty: u64,
        initial: Option<Money>,
        experience: &crate::RetailExperienceState,
    ) -> Option<Money> {
        if qty == 0 {
            return None;
        }
        self.buy_basis(local, stock, initial, Some(experience)).map(|n| {
            Money::from_cents(i64::try_from(round_even(n, SCALE)).expect("个人买入均价超过分值范围"))
        })
    }

    #[cfg(test)]
    pub(super) fn personal_cost(
        &self, local: LocalIdx, stock: StockIdx, qty: u64, initial: Option<Money>,
    ) -> Option<Money> {
        let empty = crate::RetailExperienceState::without_equity_reference();
        self.review_cost(local, stock, qty, initial, self.stored_experience(local).unwrap_or(&empty))
    }

    pub(super) fn remember_buy(
        &mut self, local: LocalIdx, stock: StockIdx, before: u64,
        initial: Option<Money>, fill: &FillFact,
    ) {
        let key = (local, stock);
        let prior = self.buy_basis(local, stock, initial, self.stored_experience(local));
        let next = match fill.side {
            Side::Sell if before == fill.qty => None,
            Side::Sell => prior,
            Side::Buy if before == 0 => Some(i128::from(fill.price) * SCALE),
            Side::Buy => prior.map(|avg| {
                crate::experience::buy_average::weighted(avg, before, fill.price, fill.qty)
            }),
        };
        self.average_buys.insert(key, next);
    }

    /// D5 #4 retail 链：零售位决策一轮（旧管线 A 类账户任务的组内化——
    /// 观察（belief entry/watchlist/information/经验反馈）+ behavior 决策
    /// （decide_retail_position_with_experience+个人分析应用）+ trace 收集
    /// + 经验行演进）。决策流=npc_seed_base 同式派生（与旧管线 A 类一致）；
    ///   个人态六件+经验行入可逆日志后写回组权威。
    ///
    /// P2-3a：`chain`/`behavior` 为本轮共享公共观察（调用方 run_round 每
    /// 轮构造一次——纯 snapshot 函数，与旧管线 T1"捕获一次共享只读"同式；
    /// 此前每位各自 build_chain_observation+等权聚合+paths 克隆，是组线程
    /// 拷贝放大主源）。等价论证同 P1-B：同轮各 NPC 的输入逐位相同。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_retail_decision(
        &mut self,
        local: LocalIdx,
        tick: u64,
        snapshot: &crate::runtime::protocol::TickSnapshot,
        market: &crate::strategy::MarketView,
        chain: &crate::session::DecisionChainObservation,
        behavior: &crate::behavior::BehaviorMarketObservation,
        information_anchors: &std::collections::BTreeMap<
            crate::StockId,
            crate::observation::information_clock::InformationTradingAnchor,
        >,
    ) -> Result<RetailSubmission, RuntimeError> {
        let group = self.group;
        let company_facts = Arc::clone(self.current_company_facts()?);
        let projection = match self.root_projection.clone() {
            Some(p) => p,
            None => {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "组 {group} retail 位 {local} 决策缺投影（无会话来源或未跑 tick）"
                    ),
                })
            }
        };
        // P2-3d：槽 take 化——原「输入 clone + 决策尾 undo clone」双深拷贝
        // 归一（journal 先记拍前值再消费；错误/panic 路径 Abort 重放
        // GroupUndo::Personal 无条件恢复 Some(prev)，槽空窗仅函数内——
        // 组线程单线程，run_round 期无并发读面）。journal 相对序不变
        //（本函数此前唯一 undo 条目=Personal，前后无其他条目交错）。
        let mut snap = match self
            .belief_states
            .get_mut(local as usize)
            .and_then(Option::take)
        {
            Some(s) => {
                self.push_undo(GroupUndo::Personal {
                    local,
                    prev: Box::new(s.clone()),
                });
                s
            }
            None => {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "组 {group} retail 位 {local} 决策缺个人态（无会话来源或未跑 tick）"
                    ),
                })
            }
        };
        let Some(&account) = projection
            .account_ids
            .get(self.roster_offset + local as usize)
        else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} retail 位 {local} 无名册 AccountId"),
            });
        };
        let Some((profiles, _)) = &self.decision else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} retail 位 {local} 缺决策档案"),
            });
        };
        let profile = &profiles[local as usize];
        #[cfg(feature = "simulation-diagnostics")]
        if profile.strategy.kind != crate::AccountKind::Retail || snapshot.tick != tick {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("Retail 观察来源 kind/tick 错配：account={account:?} kind={:?} snapshot={} tick={tick}", profile.strategy.kind, snapshot.tick),
            });
        }
        let Some(retail_style) = profile.retail_style else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} retail 位 {local} 缺零售风格投影"),
            });
        };
        // P2-3d：经验行自 snap 取走（journal 已持拍前副本——无需 clone）。
        let mut experience =
            snap.retail_experience
                .take()
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: format!("组 {group} retail 位 {local} 缺经验行投影"),
                })?;
        // 组账户 → 零售分析 ctx：持仓数量含在手和在途卖，退出经历保存在 experience。
        let acct = &self.accounts[local as usize];
        let mut positions: std::collections::BTreeMap<crate::StockId, crate::Position> =
            std::collections::BTreeMap::new();
        for idx in 0..acct.shares.len() {
            let qty = account_held_qty(acct, idx);
            let invested = acct.invested_cents.get(idx).copied().unwrap_or(0);
            let recovered = acct.recovered_cents.get(idx).copied().unwrap_or(0);
            if qty > 0 {
                positions.insert(
                    crate::StockId(idx as u32),
                    crate::Position::from_restored_parts(
                        qty,
                        acct.frozen_today.get(idx).copied().unwrap_or(0),
                        invested,
                        recovered,
                    ),
                );
            }
        }
        let held: std::collections::BTreeSet<crate::StockId> = positions.keys().copied().collect();
        let minute = snapshot
            .calendar
            .before_projection()
            .completed_shared_minute_count();
        let day = snapshot
            .calendar
            .before_projection()
            .completed_shared_session_count();
        let retail = crate::session::RetailStrategyInstance {
            data: profile.strategy.clone(),
            style: retail_style,
        };
        let ctx = crate::session::RetailAnalysisCtx {
            account,
            held: held.clone(),
            cash: crate::Money::from_cents(cash_with_pending_at(acct)),
            positions,
            minute,
            day,
            information_anchors,
            civil_date: snapshot.civil_date,
            seed: projection.session_seed,
            tick,
            library: &self.library,
            company_facts: &company_facts,
            retail,
        };
        // 观察（core——session 版同核）：belief entry/watchlist/information
        // 演进+候选评估。P2-3a：公共观察=本轮共享（调用方一次构造）。
        let observation = chain;
        // 经验行 capture 演进（旧管线 decision_snapshot_capture 的
        // capture_from_row 等价——equity 观测/持仓 dated 演进/首建；
        // 观察 core 与决策消费演进后的行）。
        {
            let moment = crate::experience::ExperienceMoment {
                civil_date: snapshot.civil_date,
                market_minute: minute,
                trading_day: day,
            };
            let mut equity = ctx.cash;
            for (code, position) in &ctx.positions {
                if position.qty() == 0 {
                    continue;
                }
                let Some(stock) = observation.market.stocks.get(code) else {
                    continue;
                };
                let market_value = stock.last_price.mul_shares(position.qty()).map_err(|e| {
                    RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} retail {account:?} 市值计算失败：{e}"),
                    }
                })?;
                equity = equity
                    .add(market_value)
                    .map_err(|e| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} retail {account:?} 权益聚合失败：{e}"),
                    })?;
                let cost_price = position.cost_price().filter(|p| p.cents() > 0);
                if !experience.feedback.stocks.contains_key(code) {
                    experience
                        .initialize_holding_dated(code, cost_price, stock.last_price, moment)
                        .map_err(|e| RuntimeError::ProtocolInvariant {
                            detail: format!("组 {group} retail {account:?} 首建经验失败：{e}"),
                        })?;
                }
                experience
                    .observe_position_dated(code, stock.last_price, moment)
                    .map_err(|e| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} retail {account:?} 持仓经验失败：{e}"),
                    })?;
            }
            if equity.cents() > 0 {
                experience
                    .observe_equity(equity)
                    .map_err(|e| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} retail {account:?} 权益经验失败：{e}"),
                    })?;
            }
        }
        // P2-3a：等权市场聚合为公共量——本轮共享（原每位各聚合一次）。
        let thirty_minute_market = behavior.thirty_minute_market;
        // P2-3d：六件自 snap 取走（journal 已持拍前副本——构建零 clone）。
        let mut personal = crate::session::PlanPersonalState {
            attention: snap.attention,
            watchlist: snap.watchlist,
            price_memory: snap.price_memory,
            history_reads: snap.history_reads,
            information: snap.information,
            belief: snap.belief,
        };
        let is_opening = snapshot.calendar.phase_before() == crate::TradingPhase::CallAuction;
        let mut drivers = std::collections::BTreeMap::new();
        let (assessments, mut _diagnostics) = crate::GameSession::observe_retail_analysis_core(
            &ctx,
            &self.plan_book,
            &experience,
            &mut personal,
            observation,
            &thirty_minute_market,
            is_opening.then_some(&mut drivers),
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!("组 {group} retail {account:?} 观察失败：{e:?}"),
        })?;
        // 决策（旧管线 decide_with_experience+apply_personal_analysis 等价）：
        // behavior+risk+dated 经验输入；rng=npc_seed_base 同式派生。
        // own 自 ctx.positions 同源组装（决策内核要求 own.positions ⊆
        // risk.positions——build_self_view 不过滤零量股，多股/零仓形态
        // 集合漂移即 panic）。
        let own = crate::strategy::SelfView {
            cash: ctx.cash,
            positions: ctx
                .positions
                .iter()
                .map(|(code, position)| {
                    (
                        *code,
                        crate::strategy::PositionView {
                            qty: position.qty(),
                            sellable_qty: position.sellable(),
                            cost_price: self.review_cost(
                                local, code.0 as StockIdx, position.qty(), position.cost_price(), &experience,
                            ),
                        },
                    )
                })
                .collect(),
        };
        // P2-3a：behavior 观察面=本轮共享引用（原每位 paths BTreeMap 克隆
        // 一次——下游 decide_* 直接消费共享引用）。
        // 原工作单仍属于本人的仓位意愿和权益。新申报不能预支退款，或复用已挂卖的股。
        // 无在途占用时共用同一视图，避免每次观察再复制一份持仓。
        let mut available = std::borrow::Cow::Borrowed(&own);
        if acct.buy_purse_held_cents != 0 || acct.pending_sell_qty.iter().any(|qty| *qty != 0) {
            let view = available.to_mut();
            view.cash = Money::from_cents(acct.cash);
            for (code, position) in &mut view.positions {
                position.sellable_qty = acct.sellable(StockIdx::try_from(code.0).expect("组内持仓须有交易部"));
            }
        }
        let mut risk_inputs = std::collections::BTreeMap::new();
        for (code, position) in &ctx.positions {
            let stock = observation.market.stocks.get(code).ok_or_else(|| {
                RuntimeError::ProtocolInvariant {
                    detail: format!("组 {group} retail {account:?} 持仓 {code:?} 无行情"),
                }
            })?;
            risk_inputs.insert(
                *code,
                crate::observation::RiskPositionInput {
                    qty: position.qty(),
                    cost_price: own.positions[code].cost_price,
                    last_price: stock.last_price,
                    peak_price_since_entry: experience
                        .stocks
                        .get(code)
                        .and_then(|row| row.peak_price_since_entry),
                },
            );
        }
        let risk = crate::observation::build_account_risk_observation(
            ctx.cash,
            &risk_inputs,
            experience.reference_equity,
            experience.peak_equity,
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!("组 {group} retail {account:?} 风险观察失败：{e}"),
        })?;
        let mut dated = experience.clone();
        dated.consecutive_failed_buys = dated
            .failure_influence(&crate::experience::ExperienceMoment {
                civil_date: snapshot.civil_date,
                market_minute: minute,
                trading_day: day,
            })
            .map_err(|e| RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} retail {account:?} 经验时刻失败：{e}"),
            })?;
        let npc_seed = crate::session::npc_rng_seed(projection.session_seed, tick, account);
        let mut rng = crate::session::SplitMix64::new(npc_seed);
        let data = profile.strategy.clone();
        // 决策组装（ZiNoiseStrategy::decide_with_experience 等价——
        // PositionDecision → intents/reviewed/trace 三面）。
        let original = crate::behavior::decide_retail_position_inner(
            &data,
            retail_style,
            market,
            &own,
            &available,
            behavior,
            &risk,
            Some(&dated),
            minute,
            &mut rng,
        );
        let position = if data.arrival_rate == 0.0 {
            original
        } else {
            // 个人分析应用（apply_personal_analysis 等价——分析驱动目标
            // 仓位修订）。
            crate::behavior::apply_personal_analysis(
                original.clone(),
                &assessments,
                &own,
                market,
                &risk,
                &dated,
                minute,
                f64::from(data.position_step_bp) / 10_000.0,
                &mut rng,
            )
        };
        let continuous = snapshot.calendar.phase_before() == crate::TradingPhase::Continuous;
        let estimate = position
            .code
            .filter(|code| {
                (is_opening && position.executable_delta_shares != 0)
                    || (continuous
                        && position.reason == crate::behavior::DecisionReason::PersonalAnalysis
                        && position.desired_delta_shares != 0
                        && snapshot.stocks[code.0 as usize].daily_active_trade_count == 0)
            })
            .and_then(|code| {
                // 同一人、同一股、同一交易日保持相同分歧，不因重复观察重抽估价。
                let key = (day << 32) | u64::from(code.0);
                let mut opening_rng =
                    crate::session::SplitMix64::new(crate::session::npc_rng_seed(
                        projection.session_seed ^ u64::from_le_bytes(*b"open-bid"),
                        key,
                        account,
                    ));
                crate::strategy::OpeningEstimate::observe(
                    &snapshot.stocks[code.0 as usize].daily_bars,
                    retail_style,
                    assessments.get(&code),
                    &mut opening_rng,
                )
            });
        let quote_ctx = position.code.and_then(|code| {
            let stock_pub = snapshot.stocks.get(code.0 as usize)?;
            let bid_depth_shares = stock_pub.depth_bids.iter().map(|(_, qty)| *qty).sum();
            Some(crate::strategy::RetailQuoteContext {
                // 首笔前复用当日分歧，允许本人的分析分数更新。成交后恢复分钟参考价。
                pre_trade_reference: estimate
                    .filter(|_| continuous)
                    .map(|view| {
                        let last = market.stocks[&code].last_price;
                        // 有本人挂单时无法排除盘口包含本人的报价，不据此追价。
                        if acct.foreign_active[code.0 as usize] != 0 {
                            view.reference(last)
                        } else {
                            view.before_trade(last, stock_pub.best_bid, stock_pub.best_ask, data.chase_prob)
                        }
                    }),
                continuous,
                dispersion_seed: npc_seed ^ 0x9E37_79B9_7F4A_7C15,
                bid_depth_shares,
            })
        });
        let (intents, cancel) = submit_or_review_retail_quote(
            acct,
            snapshot.calendar.phase_before(),
            &data,
            &position,
            market,
            &available,
            &self.config,
            estimate.filter(|_| is_opening),
            quote_ctx,
        );
        let reviewed_stocks: std::collections::BTreeSet<crate::StockId> =
            position.code.iter().cloned().collect();
        let urgency = crate::plans::urgency::risk::assess_personal_risk_urgency(
            Some(&position),
            Some(&risk),
            &projection.urgency_policy,
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!("组 {group} retail {account:?} 紧迫度评估失败：{e}"),
        })?;
        // 经验行演进（旧管线归并面：reviewed 股 observe_stock+未持仓修剪）。
        for code in &reviewed_stocks {
            experience.observe_stock(code, minute);
        }
        experience.prune_watchlist(&held);
        let motive = position
            .code
            .filter(|_| is_opening && !intents.is_empty())
            .map(|code| {
                use crate::behavior::DecisionReason::*;
                let bp = |value: f64| (value * 10_000.).round() as i32;
                let held = risk.positions.get(&code);
                let pnl = held.and_then(|row| row.unrealized_return);
                let (observed, threshold) = match position.reason {
                    PositionRisk => (pnl, Some(-data.stop_loss_threshold)),
                    TakeProfit => (pnl, Some(data.take_profit_threshold)),
                    AccountDrawdown => (
                        risk.drawdown_from_peak,
                        Some(-2. * data.stop_loss_threshold),
                    ),
                    LiquidityNeed => (
                        Some(available.cash.cents() as f64 / risk.equity.cents() as f64),
                        Some(f64::from(data.position_step_bp) / 10_000.),
                    ),
                    ProfitGiveback => (held.and_then(|row| row.drawdown_from_position_peak), None),
                    _ => (pnl, None),
                };
                let score = match assessments.get(&code) {
                    Some(crate::plans::CandidateAssessment::Scored { score, .. })
                        if position.reason == PersonalAnalysis =>
                    {
                        Some(score.value())
                    }
                    _ => None,
                };
                OpeningMotive::Retail {
                    account,
                    style: retail_style,
                    action: position.action,
                    reason: position.reason,
                    score,
                    driver: drivers.get(&code).copied(),
                    basis: risk_inputs
                        .get(&code)
                        .and_then(|input| input.cost_price.map(|cost| (cost, input.last_price))),
                    observed_bp: observed.map(bp),
                    threshold_bp: threshold.map(bp),
                }
            });
        #[cfg(feature = "simulation-diagnostics")]
        let choice = crate::runtime::diagnostics::ObservedChoice::Retail {
            code: position.code,
            style: retail_style,
            action: position.action,
            reason: position.reason,
        };
        // trace 收集（本拍缓冲——驱动器段投影 session）。
        self.retail_traces
            .push(crate::session::RetailDecisionTrace {
                account,
                decision: position,
                execution_urgency: urgency,
            });
        // 意图 → PendingOp。
        let mut ops = Vec::with_capacity(intents.len());
        for intent in intents {
            if let Some(mut op) = crate::runtime::decision::intent_to_pending(intent, market) {
                op.local = local;
                ops.push(op);
            }
        }
        #[cfg(feature = "simulation-diagnostics")]
        {
            let causal_facts = _diagnostics.take_runtime_facts();
            let mut record = _diagnostics.into_runtime_trace(
                account,
                tick,
                &personal.belief,
                Vec::new(),
                Vec::new(),
                Vec::new(),
            );
            // 分析候选与真实行为选股都属于本次检查；不能扩为未检查的全市场。
            record.codes.extend(reviewed_stocks.iter().copied());
            record
                .codes
                .extend(ops.iter().map(|op| crate::StockId(u32::from(op.stock))));
            record.codes.sort_unstable();
            record.codes.dedup();
            self.round_decision_traces
                .push(crate::runtime::diagnostics::GroupDecisionTrace {
                    owner: (group, local),
                    choice,
                    kind: crate::AccountKind::Retail,
                    record: Arc::new(record),
                    causal_facts,
                    plan_before: Default::default(),
                });
        }
        // 组态写回（个人态六件+经验行）。P2-3d：undo 已在 take 时记录；
        // 写回字段自 personal move（personal 此后无消费——六件 clone 归零）。
        if let Some(slot) = self.belief_states.get_mut(local as usize) {
            *slot = Some(crate::runtime::world::BeliefParticipantSnapshot {
                watchlist: personal.watchlist,
                price_memory: personal.price_memory,
                information: personal.information,
                belief: personal.belief,
                attention: personal.attention,
                history_reads: personal.history_reads,
                retail_experience: Some(experience),
            });
        }
        // P2-1a：retail 位生产写回=dirty（EchoBelief 掩码+驱动器重装面）。
        if let Some(flag) = self.belief_dirty.get_mut(local as usize) {
            *flag = true;
        }
        Ok(RetailSubmission {
            ops,
            motive,
            cancel,
        })
    }
}
