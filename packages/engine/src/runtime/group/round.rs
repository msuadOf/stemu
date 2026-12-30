use super::*;

// 两种策略、外部请求与测试脚本共用的待执行操作。
enum Pending {
    Op(PendingOp),
    SimpleOp(PendingOp),
    SimpleCancel {
        local: LocalIdx,
        stock: StockIdx,
        serial: u64,
    },
    RetailOp(PendingOp, Option<OpeningMotive>),
    InstitutionOp(crate::PlanId, PendingOp),
    InventoryOp(PendingOp, Option<OpeningMotive>),
    #[cfg(feature = "simulation-diagnostics")]
    ObservedNpcOp {
        kind: crate::AccountKind,
        observed_tick: u64,
        op: PendingOp,
    },
    ExternalOp(PendingOp),
    CancelAll {
        local: LocalIdx,
        stock: StockIdx,
        #[cfg(feature = "simulation-diagnostics")]
        source: crate::runtime::diagnostics::OperationSource,
    },
}
mod simple;

impl GroupState {
    /// 执行一轮：脚本计划 → 实体扣除（记逆操作）→ 分段 flush → GroupReport。
    pub(super) fn run_round(
        &mut self,
        tick: u64,
        round: u32,
        desk_txs: &[Sender<crate::runtime::protocol::DeskMsg>],
        up_tx: &CoordinatorSender<UpMsg>,
    ) -> Result<(), RuntimeError> {
        #[cfg(feature = "simulation-diagnostics")]
        self.round_decision_traces.clear();
        #[cfg(feature = "simulation-diagnostics")]
        let group = self.group;
        // D4 相位计时：决策段（decide_data 内联/测试脚本产计划）。
        crate::verification_evidence::enter_phase(
            crate::session::pipeline::TickPhase::DecisionAndContinuation,
        );
        let mut pendings: Vec<Pending> = Vec::new();
        let mut momentum_reviews = Vec::new();
        let mut hot_cancels = std::collections::BTreeSet::new();
        // D3a-3：profiles 借用期内的 next_due 重排待办（undo 入账延后到
        // 借用释放——Sol 二审修复集 5 语义不变）。
        let mut pending_next_due: Vec<(LocalIdx, u64)> = Vec::new();
        let mut continuation = false;
        let mut due_npcs = 0u64;
        let mut decide_calls = 0u64;
        let mut cancel_intents_skipped = 0u64;
        let mut panic_payload: Option<String> = None;
        let mut stall: Option<Duration> = None;
        // D3b 件 3：belief 链定向撤单目标（决策块内收集，缓冲创建后下发）。
        let mut chain_cancels: Vec<(LocalIdx, StockIdx, u64)> = Vec::new();
        #[cfg(test)]
        let mut lifecycle_actions_for_test = Vec::new();
        if self.decision.is_some() && self.config.strategy_mode == crate::StrategyMode::Simple {
            if round == 0 {
                let count = self.plan_simple(tick, &mut pendings)?;
                due_npcs = count;
                decide_calls = count;
            }
        } else if let Some((profiles, gap)) = &mut self.decision {
            // Continue 轮跳过普通 due 筛选（F §4.3）——只推进计划链；
            // 测试脚本路径不受限（脚本按轮定义行为，是续行注入面）。
            if round > 0 {
                let _ = (profiles, gap);
            } else {
                let snapshot =
                    self.snapshot
                        .clone()
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: format!(
                                "组 {} 决策缺快照（Start 未达即 Continue？）",
                                self.group
                            ),
                        })?;
                let group_mix = (self.group as u64).wrapping_mul(0x9E3779B9);
                // 每组每轮只建一次市场视图和各股公开异动，候选账户按自身敞口与关注列表取信号。
                let shared_market = crate::runtime::decision::build_market_view(&snapshot);
                let signals = crate::session::AttentionSignals::new(&shared_market).with_rhythm(
                    self.config.intraday_u_curve_enabled,
                    snapshot.calendar.phase_before(),
                    snapshot.calendar.observation_instant_before().second_of_day(),
                );
                // D3a-3：belief 位的决策链轮（observe 直调——方向 A 深移植）
                // 与 retail 的 decide_data 轮分离：due 判定+重排在 profiles
                // 借用内完成（Sol 二审修复集 5 的 undo 语义），observe 链
                // 在借用外执行（组态/簿的演进借用互斥）。
                let mut chain_due: Vec<LocalIdx> = Vec::new();
                // D5 #4 retail 链：retail 位（个人态在位+零售风格）的
                // 决策延后到借用释放（组态写回与决策档案借用互斥）。
                let mut retail_due: Vec<LocalIdx> = Vec::new();
                {
                    // ⑤a 收袋刀：due 候选源——heap 延迟删除筛选（默认）。
                    // 原全名册线性扫描 O(名册)/拍（B fixture 20000 位/组，
                    // perf 实锤 run_round 符号内 ~55-60% 为扫描面：stride
                    // 0x240 决策档流读+belief_states/chain_params/
                    // retail_style 三查询对未 due 位全部空转）。延迟删除
                    // 模式：next_due 变化点 push 新值（evaluate 重排/
                    // ForceDue/undo 恢复/构造），pop 时核验
                    // profiles[local].next_due==弹出值（陈旧项丢弃）。
                    // 等价合同（pop_due 序不变）：筛出集=={local :
                    // next_due≤tick}（不变式：∀local 当前值项在堆或已被
                    // 本轮 pop——每写点必 push；pop 仅消费 ≤tick 项）；
                    // sort by local=原全扫描处理序（RNG 流/pendings 序
                    // 逐位不变）；dedup=「每账户恰一次」（同值重复 push
                    // 容忍）。cfg(test) 全扫描对照路径承载双跑等价测试。
                    #[cfg(test)]
                    let full_scan = DUE_FILTER_FULL_SCAN.load(Ordering::Relaxed);
                    #[cfg(not(test))]
                    let full_scan = false;
                    let due_candidates: Vec<LocalIdx> = if full_scan {
                        // ⑤a 红证锚（cfg(test)）：对照路径触达=名册长/拍。
                        #[cfg(test)]
                        DUE_FILTER_TOUCHED.fetch_add(profiles.len() as u64, Ordering::Relaxed);
                        (0..profiles.len() as LocalIdx).collect()
                    } else {
                        let mut due_locals: Vec<LocalIdx> = Vec::new();
                        while let Some(&std::cmp::Reverse((due_tick, local))) = self.due_heap.peek()
                        {
                            if due_tick > tick {
                                break;
                            }
                            self.due_heap.pop();
                            #[cfg(test)]
                            DUE_FILTER_TOUCHED.fetch_add(1, Ordering::Relaxed);
                            // 延迟删除核验：弹出值≠当前 next_due=陈旧项
                            //（已被 evaluate/ForceDue/undo 改排），丢弃。
                            if profiles[local as usize].next_due == due_tick {
                                due_locals.push(local);
                            }
                        }
                        // 处理序=local 升序（与原全扫描序一致）；dedup
                        // 容忍同值重复 push（undo 恢复 push 回原值等形态）。
                        due_locals.sort_unstable();
                        due_locals.dedup();
                        due_locals
                    };
                    for local in due_candidates {
                        let participant = self.belief_states
                            .get(local as usize)
                            .and_then(Option::as_ref);
                        let belief_seeded = participant.is_some();
                        let account = &self.accounts[local as usize];
                        let watchlist = participant.map(|person| &person.watchlist);
                        let signal = signals.reaction(
                            account.attention_signal(&signals, watchlist),
                            watchlist,
                            profiles[local as usize].attention_base,
                            self.ticks_per_day,
                        );
                        // D5 #4：链位判定加链参数面——retail 位个人态在位
                        // 但无机构链参数，走 retail 链（观察+behavior 决策）。
                        let chain_params_seeded = self.root_projection.as_ref().is_some_and(|p| {
                            p.chain_params
                                .get(self.roster_offset + local as usize)
                                .is_some_and(|c| c.is_some())
                        });
                        let chain_local =
                            self.root_projection.is_some() && belief_seeded && chain_params_seeded;
                        let retail_local = self.root_projection.is_some()
                            && belief_seeded
                            && !chain_params_seeded
                            && profiles[local as usize].retail_style.is_some();
                        if chain_local || retail_local {
                            if tick < profiles[local as usize].next_due {
                                continue;
                            }
                            // D5 #2：signal-based evaluate 门（旧管线
                            // evaluate_candidate_with_signal 同式：共享续流+
                            // observe 门+wait 采样；observe=false 只重排不
                            // 决策（链轮跳过——决策频率语义与旧管线对齐，
                            // 此前均匀 gap 近似使 epoch 双轨显红）。
                            let (observes, prev_due) = crate::runtime::decision::evaluate_attention(
                                &mut profiles[local as usize],
                                signal,
                                tick,
                            );
                            due_npcs += 1;
                            pending_next_due.push((local, prev_due));
                            // ⑤a：重排即 dirty 项——push 新值（延迟删除：
                            // 旧堆项留给 pop 时核验丢弃）。
                            self.due_heap.push(std::cmp::Reverse((
                                profiles[local as usize].next_due,
                                local,
                            )));
                            // P2-3e：evaluate 消费过 RNG/重排 next_due——
                            // 稀疏上行演进位标记（observe=false 也演进）。
                            self.attention_evolved.push(local);
                            if observes {
                                decide_calls += 1;
                                if chain_local {
                                    chain_due.push(local);
                                } else {
                                    retail_due.push(local);
                                }
                            }
                            continue;
                        }
                        // D5 #2：due 外判（decide_account 内判已随纯决策化
                        // 移除——调用方控制契约）。
                        if tick < profiles[local as usize].next_due {
                            continue;
                        }
                        // D5 #2：retail 同式 evaluate 门（observe=false 只
                        // 重排不决策）。
                        let (observes, prev_due) = crate::runtime::decision::evaluate_attention(
                            &mut profiles[local as usize],
                            signal,
                            tick,
                        );
                        due_npcs += 1;
                        pending_next_due.push((local, prev_due));
                        // ⑤a：重排即 dirty 项——push 新值（同上链位分支）。
                        self.due_heap.push(std::cmp::Reverse((
                            profiles[local as usize].next_due,
                            local,
                        )));
                        // P2-3e：同上——稀疏上行演进位标记。
                        self.attention_evolved.push(local);
                        if observes {
                            decide_calls += 1;
                            let (ops, cancels, reviews) = decide_account_with_queue_access(
                                &mut profiles[local as usize],
                                group_mix,
                                tick,
                                local,
                                &shared_market,
                                account,
                                &self.config,
                                Some(snapshot.calendar.phase_before()),
                            );
                            for (stock, price) in reviews {
                                momentum_reviews.push((local, stock, price));
                            }
                            cancel_intents_skipped += cancels as u64;
                            self.cancel_intents_total += cancels as u64;
                            #[cfg(feature = "simulation-diagnostics")]
                            let observed_kind = if profiles[local as usize].strategy.kind
                                == crate::AccountKind::Hot
                            {
                                if let Some(projection) = self.root_projection.as_ref() {
                                    let account = projection
                                        .account_ids
                                        .get(self.roster_offset + local as usize)
                                        .copied()
                                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                                            detail: format!(
                                                "Hot 观察缺真实名册：group={group} local={local}"
                                            ),
                                        })?;
                                    if snapshot.tick != tick {
                                        return Err(RuntimeError::ProtocolInvariant {
                                            detail: format!(
                                                "Hot 观察 snapshot tick 错配：{} != {tick}",
                                                snapshot.tick
                                            ),
                                        });
                                    }
                                    self.round_decision_traces.push(
                                        crate::runtime::diagnostics::GroupDecisionTrace {
                                            owner: (group, local),
                                            choice: crate::runtime::diagnostics::ObservedChoice::Hot(profiles[local as usize].strategy.hot_style),
                                            kind: crate::AccountKind::Hot,
                                            record: Arc::new(
                                                crate::diagnostics::NpcDecisionTraceRecord {
                                                    account,
                                                    tick,
                                                    source_report_ids: Vec::new(),
                                                    expectation_method: None,
                                                    plan_ids: Vec::new(),
                                                    plan_changes: Vec::new(),
                                                    budget_constraints: Vec::new(),
                                                    order_ids: Vec::new(),
                                                    codes: shared_market
                                                        .stocks
                                                        .keys()
                                                        .copied()
                                                        .collect(),
                                                },
                                            ),
                                            causal_facts: vec![
                                            crate::diagnostics::causal::CausalFactKind::Decision {
                                                account,
                                            },
                                        ],
                                            plan_before: Default::default(),
                                        },
                                    );
                                    Some(crate::AccountKind::Hot)
                                } else {
                                    // 孤立协议 fixture 没有 Session 名册，不能补造来源身份。
                                    None
                                }
                            } else {
                                None
                            };
                            for op in ops {
                                let op = if profiles[local as usize].strategy.kind == crate::AccountKind::Hot {
                                    let Some(safe) = coordination::coordinate_hot(
                                        &self.own_limits,
                                        &snapshot,
                                        self.root_projection.as_deref(),
                                        op,
                                        &mut hot_cancels,
                                    )? else {
                                        continue;
                                    };
                                    safe
                                } else {
                                    op
                                };
                                #[cfg(feature = "simulation-diagnostics")]
                                if let Some(kind) = observed_kind {
                                    pendings.push(Pending::ObservedNpcOp {
                                        kind,
                                        observed_tick: tick,
                                        op,
                                    });
                                    continue;
                                }
                                pendings.push(Pending::Op(op));
                            }
                        }
                    }
                }
                // retail 的 undo 入账 + belief 位 observe 链（借用已释放）。
                for (local, prev_due) in std::mem::take(&mut pending_next_due) {
                    self.decide_calls_total += 1;
                    self.push_undo(GroupUndo::NextDue {
                        local,
                        prev: prev_due,
                    });
                }
                let information_anchors = if !chain_due.is_empty() || !retail_due.is_empty() {
                    Some(Arc::new(
                        crate::session::information_anchor::information_trading_anchors(
                            snapshot.calendar.day().day_model(),
                            snapshot.calendar.before_projection(),
                        )
                        .map_err(|error| {
                            RuntimeError::ProtocolInvariant {
                                detail: error.to_string(),
                            }
                        })?,
                    ))
                } else {
                    None
                };
                for local in chain_due {
                    let (_record, child_ops, cancels) = self.run_chain_decision(
                        local,
                        tick,
                        true,
                        Arc::clone(
                            information_anchors
                                .as_ref()
                                .expect("非空 chain_due 已准备同批 anchor"),
                        ),
                    )?;
                    #[cfg(test)]
                    lifecycle_actions_for_test.extend(_record.lifecycle_actions_for_test);
                    let mut new_plan_stocks: Vec<StockIdx> = Vec::new();
                    for (plan, op) in child_ops {
                        new_plan_stocks.push(op.stock);
                        pendings.push(Pending::InstitutionOp(plan, op));
                    }
                    new_plan_stocks.extend(cancels.iter().map(|&(_, stock, _)| stock));
                    chain_cancels.extend(cancels);
                    // 开盘按上一拍指示量价考虑底仓试单，连续竞价沿用日内做 T。
                    // 本拍计划发单或申请撤单的证券先等待回报，避免立即补回冲突单。
                    let opening = snapshot.calendar.phase_before() == crate::TradingPhase::CallAuction;
                    if opening || snapshot.calendar.phase_before() == crate::TradingPhase::Continuous {
                        for op in self.emit_institution_intraday_t0_ops(
                            local,
                            tick,
                            &snapshot,
                            &new_plan_stocks,
                        )? {
                            #[cfg(feature = "simulation-diagnostics")]
                            {
                                // 做 T 使用本次机构观察，但没有母单。其持仓股可能不在长期分析候选中。
                                let trace = self.round_decision_traces.last_mut().filter(|trace| {
                                    trace.owner == (group, op.local)
                                        && trace.kind == crate::AccountKind::Inst
                                        && trace.record.tick == tick
                                }).ok_or_else(|| RuntimeError::ProtocolInvariant {
                                    detail: format!("机构做 T 缺当次观察：group={group} local={local} tick={tick}"),
                                })?;
                                let codes = &mut Arc::make_mut(&mut trace.record).codes;
                                let code = crate::StockId(u32::from(op.stock));
                                if let Err(index) = codes.binary_search(&code) {
                                    codes.insert(index, code);
                                }
                            }
                            let motive = opening.then(|| {
                                let account = self.belief_states[local as usize]
                                    .as_ref()
                                    .expect("底仓报价已核对信念簿")
                                    .belief
                                    .npc();
                                let (indicative, matched) = snapshot.stocks[op.stock as usize]
                                    .opening_indicative
                                    .expect("开盘底仓报价已核对虚拟量价");
                                OpeningMotive::Inventory {
                                    account,
                                    side: op.side,
                                    indicative,
                                    matched,
                                }
                            });
                            pendings.push(Pending::InventoryOp(op, motive));
                        }
                    }
                }
                // D5 #4 retail 链：观察+决策+trace+经验行（组内权威）。
                // P1-B：复用本轮共享公共视图（原每轮零售位再建一次——
                // 同 snapshot 纯函数，逐位等价）。
                // P2-3a：链观察/等权聚合/behavior 价径面同样上移每轮一次
                //（原每位 build_chain_observation+聚合+paths 克隆——组线程
                // 拷贝放大主源；同轮输入逐位相同 ⇒ 等价论证同 P1-B）。
                if !retail_due.is_empty() {
                    let projection = self.root_projection.as_ref().ok_or_else(|| {
                        RuntimeError::ProtocolInvariant {
                            detail: format!(
                                "组 {} 零售公共观察缺投影（retail 位分类前置已要求投影在位——结构性不可达）",
                                self.group
                            ),
                        }
                    })?;
                    let chain = build_chain_observation(
                        &self.observation_inputs,
                        &snapshot,
                        self.ticks_per_day,
                        projection.auction_ticks,
                        projection.closing_auction_ticks,
                        &self.library,
                        self.current_company_facts()?,
                    );
                    let returns: std::collections::BTreeMap<crate::StockId, Option<f64>> = chain
                        .paths
                        .iter()
                        .map(|(stock, path)| (*stock, path.thirty_minute.return_ratio))
                        .collect();
                    let thirty_minute_market =
                        crate::observation::build_equal_weight_market_observation(&returns)
                            .map_err(|e| RuntimeError::ProtocolInvariant {
                                detail: format!("组 {} 零售公共观察市场聚合失败：{e}", self.group),
                            })?;
                    let behavior = crate::behavior::BehaviorMarketObservation {
                        price_paths: chain.paths.clone(),
                        thirty_minute_market,
                    };
                    let information_anchors = information_anchors
                        .as_ref()
                        .expect("非空 retail_due 已准备同批 anchor");
                    for local in retail_due {
                        let RetailSubmission {
                            ops,
                            motive,
                            cancel,
                        } = self.run_retail_decision(
                            local,
                            tick,
                            &snapshot,
                            &shared_market,
                            &chain,
                            &behavior,
                            information_anchors,
                        )?;
                        if let Some(stock) = cancel {
                            pendings.push(Pending::CancelAll {
                                local,
                                stock,
                                #[cfg(feature = "simulation-diagnostics")]
                                source: crate::runtime::diagnostics::OperationSource::RetailCancelAll,
                            });
                        }
                        for op in ops {
                            pendings.push(Pending::RetailOp(op, motive));
                        }
                    }
                }
            }
        } else {
            let plan = (self.script)(tick, round);
            panic_payload = plan.panic_payload;
            stall = plan.stall;
            continuation = plan.continuation;
            for c in &plan.cancels {
                pendings.push(Pending::CancelAll {
                    local: c.local,
                    stock: c.stock,
                    #[cfg(feature = "simulation-diagnostics")]
                    source: crate::runtime::diagnostics::OperationSource::NonPlayerUnresolved,
                });
            }
            for p in &plan.places {
                pendings.push(Pending::Op(crate::runtime::decision::PendingOp {
                    local: p.local,
                    stock: p.stock,
                    side: p.side,
                    routed: RoutedPrice::Fixed(p.price),
                    purse_reference: p.price,
                    qty: p.qty,
                }));
            }
        }
        // 外部注入计划（玩家意图路由，D2）：并入扣除路径（一次消费即清）。
        let external = std::mem::take(&mut self.external_pending);
        for op in external {
            pendings.push(Pending::ExternalOp(op));
        }
        // D5 终程：外部定向撤单延迟到下单 flush 之后（同批 Place+Cancel
        // 的 desk 到达序——Cancel 须晚于 Place 才能命中）。
        let external_cancels = std::mem::take(&mut self.external_cancels);
        // 计划链推进（批 6）：轮 0=根命令（空结果输入）；轮 k=按本 tick 已见
        // FillFact 推进（Continue 轮先落账再续行——staging 已在 handle_continue
        // 应用，plan_fills 随落账收集）。跨股产物并入同一扣除路径。
        let mut plans_pending = false;
        let fills = std::mem::take(&mut self.plan_fills);
        for plan in self.plans.iter_mut() {
            let step = plan.next_step(&fills);
            for op in step.ops {
                pendings.push(Pending::Op(op));
            }
            plans_pending |= step.has_more_steps;
        }
        continuation |= plans_pending;
        // step_frame 接轨前置约束① fixture 通道：一次性强制续行标记
        //（消费即清——仅驱动 Continue 轮的触发面，不改决策/落账语义）。
        #[cfg(test)]
        if self.force_continuation {
            self.force_continuation = false;
            continuation = true;
        }
        if let Some(payload) = panic_payload {
            std::panic::panic_any(payload);
        }
        if let Some(stall) = stall {
            libos::thread_facade::sleep_current(stall);
        }
        let group = self.group;
        let n_stocks = self.accounts.first().map(|a| a.shares.len()).unwrap_or(0);
        let mut buffers: Vec<Vec<DeskIn>> = vec![Vec::new(); n_stocks];
        // D3b 件 3：定向撤单路由（DeskIn::Cancel{owner, order}——与本轮
        // 下单共用分段 flush 缓冲；票保留至 Closed 实体释放——identity
        // 匹配的 release 路径已有）。
        for (local, stock, serial) in chain_cancels {
            if !self.stock_is_open(stock)? {
                continue;
            }
            buffers[stock as usize].push(DeskIn::Cancel {
                owner: (group, local),
                order: (stock, serial),
                #[cfg(feature = "simulation-diagnostics")]
                source: crate::runtime::diagnostics::OperationSource::InstitutionCancel,
            });
        }
        let mut buffered = 0usize;
        // 与新单用同一股票的 FIFO，先撤后报，仍按旧单资金和库存尚未返还校验。
        for (local, stock, serial) in hot_cancels {
            if self.stock_is_open(stock)? {
                buffers[stock as usize].push(DeskIn::Cancel {
                    owner: (group, local),
                    order: (stock, serial),
                    #[cfg(feature = "simulation-diagnostics")]
                    source: crate::runtime::diagnostics::OperationSource::HotConflictCancel {
                        observed_tick: tick,
                    },
                });
                buffered += 1;
            }
        }
        for (local, stock, price) in momentum_reviews {
            if self.stock_is_open(stock)? {
                buffers[stock as usize].push(DeskIn::CancelBidsBelow {
                    owner: (group, local),
                    price,
                });
                buffered += 1;
            }
        }
        let mut external_cancel_buffer: Vec<(LocalIdx, crate::runtime::StockIdx, u64)> = external_cancels;
        let mut ops_sent = if round == 0 {
            self.send_issuer_repurchase(desk_txs)?
        } else {
            0
        };
        // D4 相位计时：账户校验段（purse/持仓扣除+在途登记）。
        crate::verification_evidence::enter_phase(
            crate::session::pipeline::TickPhase::AccountValidation,
        );
        // 对齐撤单先于下单（同批次 FIFO；脚本顺序保证）。
        for pending in &pendings {
            if let Pending::SimpleCancel { local, stock, serial } = *pending {
                buffers[stock as usize].push(DeskIn::Cancel {
                    owner: (group, local),
                    order: (stock, serial),
                    #[cfg(feature = "simulation-diagnostics")]
                    source: self.simple_source(local, tick),
                });
                buffered += 1;
                if buffered >= self.chunk {
                    ops_sent += flush_buffers(&mut buffers, desk_txs, tick, round, group, false)?;
                    buffered = 0;
                }
                continue;
            }
            let Pending::CancelAll {
                local,
                stock,
                #[cfg(feature = "simulation-diagnostics")]
                source,
            } = *pending else {
                continue;
            };
            if !self.stock_is_open(stock)? {
                self.round_rejections.push(crate::runtime::DeskReceipt {
                    order: (stock, 0),
                    owner: (group, local),
                    kind: crate::runtime::ReceiptKind::ExchangeClosed,
                });
                continue;
            }
            let active = self.accounts[local as usize].foreign_active[stock as usize];
            if active > 0 {
                buffers[stock as usize].push(DeskIn::CancelAll {
                    owner: (group, local),
                    #[cfg(feature = "simulation-diagnostics")]
                    source,
                });
                buffered += 1;
            }
        }
        for pending in &pendings {
            let p = match pending {
                Pending::Op(op)
                | Pending::SimpleOp(op)
                | Pending::InventoryOp(op, _)
                | Pending::RetailOp(op, _)
                | Pending::InstitutionOp(_, op) => *op,
                Pending::ExternalOp(op) => *op,
                #[cfg(feature = "simulation-diagnostics")]
                Pending::ObservedNpcOp { op, .. } => *op,
                _ => continue,
            };
            #[cfg(feature = "simulation-diagnostics")]
            let source = match pending {
                Pending::SimpleOp(op) => self.simple_source(op.local, tick),
                Pending::InventoryOp(..) => crate::runtime::diagnostics::OperationSource::ObservedNpc {
                    kind: crate::AccountKind::Inst,
                    observed_tick: tick,
                },
                Pending::RetailOp(..) => crate::runtime::diagnostics::OperationSource::ObservedNpc {
                    kind: crate::AccountKind::Retail,
                    observed_tick: tick,
                },
                Pending::ExternalOp(_) => crate::runtime::diagnostics::OperationSource::PlayerExternal,
                Pending::InstitutionOp(plan, _) => {
                    crate::runtime::diagnostics::OperationSource::InstitutionPlan {
                        plan: *plan,
                        observed_tick: tick,
                    }
                }
                Pending::ObservedNpcOp {
                    kind,
                    observed_tick,
                    ..
                } => crate::runtime::diagnostics::OperationSource::ObservedNpc {
                    kind: *kind,
                    observed_tick: *observed_tick,
                },
                _ => crate::runtime::diagnostics::OperationSource::NonPlayerUnresolved,
            };
            let motive = match pending {
                Pending::RetailOp(_, motive) | Pending::InventoryOp(_, motive) => *motive,
                Pending::InstitutionOp(id, _)
                    if self.snapshot.as_ref().is_some_and(|s| {
                        s.calendar.phase_before() == crate::TradingPhase::CallAuction
                    }) =>
                {
                    let plan = self.plan_book.plan(*id).expect("机构子单引用当前计划");
                    Some(OpeningMotive::Plan {
                        account: plan.account(),
                        opinion: plan.opinion(),
                    })
                }
                _ => None,
            };
            let owner = (group, p.local);
            if !self.stock_is_open(p.stock)? {
                self.round_rejections.push(crate::runtime::DeskReceipt {
                    order: (p.stock, 0),
                    owner,
                    kind: crate::runtime::ReceiptKind::ExchangeClosed,
                });
                continue;
            }
            // Sol 复审修复 3（校验顺序）：竞价相位×市价门禁**先于**资源
            // 校验——保证相位显式回执可达（资源不足不误吞相位拒收；
            // 对齐旧管线相位门禁在市场层入口的次序）。相位基准
            // phase_at(tick−1)（与 desk 受理同窗——D5 off-by-one 口径）。
            if matches!(p.routed, crate::runtime::protocol::RoutedPrice::Market) {
                let snapshot =
                    self.snapshot
                        .as_ref()
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: "市价准入缺同拍 snapshot".to_owned(),
                        })?;
                let in_auction = matches!(
                    snapshot.calendar.phase_before(),
                    crate::TradingPhase::CallAuction | crate::TradingPhase::ClosingAuction
                );
                if in_auction {
                    self.skipped_orders += 1;
                    self.round_rejections.push(crate::runtime::DeskReceipt {
                        order: (p.stock, 0),
                        owner,
                        kind: crate::runtime::ReceiptKind::AuctionLimitOrderRequired,
                    });
                    continue;
                }
            }
            match p.side {
                Side::Buy => {
                    // purse = 最坏情况对价 + 佣金上限 + 过户费上限（F §1.5；
                    // `fees.rs buy_purse_limit`，与现引擎预留同口径。符号价/市价
                    // 的最坏情况 = 日涨停（`purse_reference`，F §1.5）。
                    let purse = buy_purse_limit(
                        &self.config,
                        Money::from_cents(p.purse_reference.max(1)),
                        p.qty,
                        Money::ZERO,
                    )
                    .map_err(|e| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} purse 计算失败：{e:?}"),
                    })?
                    .cents();
                    let acct = self.acct_mut(p.local)?;
                    if acct.cash < purse {
                        // 严格所有权：在途退款未到账 ⇒ skip（不部分执行）。
                        // Sol 复审修复 2：计数不替代玩家回执——显式
                        // InsufficientCash 进本轮回执流。
                        self.skipped_orders += 1;
                        self.round_rejections.push(crate::runtime::DeskReceipt {
                            order: (p.stock, 0),
                            owner,
                            kind: crate::runtime::ReceiptKind::InsufficientCash,
                        });
                        continue;
                    }
                    acct.cash -= purse;
                    acct.foreign_active[p.stock as usize] += 1;
                    // Sol 五审：在途买占用镜像（全部买单——公开现金口径
                    // 的加回面；成交/退款由 apply_staging 实体驱动减）。
                    acct.buy_purse_held_cents += purse;
                    self.push_undo(GroupUndo::Cash {
                        local: p.local,
                        delta: -purse,
                    });
                    self.push_undo(GroupUndo::BuyPurseHeld {
                        local: p.local,
                        delta: purse,
                    });
                    self.push_undo(GroupUndo::ForeignActive {
                        local: p.local,
                        stock: p.stock,
                        delta: 1,
                    });
                    buffers[p.stock as usize].push(DeskIn::Place {
                        player_order: matches!(pending, Pending::ExternalOp(_)),
                        motive,
                        owner,
                        side: p.side,
                        price: p.routed,
                        qty: p.qty,
                        purse,
                        #[cfg(feature = "simulation-diagnostics")]
                        source,
                    });
                    buffered += 1;
                }
                Side::Sell => {
                    let lot = u64::from(self.lot);
                    let acct = self.acct_mut(p.local)?;
                    let sellable = acct.sellable(p.stock);
                    if p.qty > sellable {
                        // 含 T+1：当日买入不可卖。Sol 复审修复 2：显式
                        // InsufficientShares 回执（计数不替代玩家结果）。
                        self.skipped_orders += 1;
                        self.round_rejections.push(crate::runtime::DeskReceipt {
                            order: (p.stock, 0),
                            owner,
                            kind: crate::runtime::ReceiptKind::InsufficientShares,
                        });
                        continue;
                    }
                    // 零股须一次性卖出：非整手数量只允许恰好等于全部可卖零头。
                    if p.qty % lot != 0 && p.qty != sellable {
                        self.skipped_orders += 1;
                        self.round_rejections.push(crate::runtime::DeskReceipt {
                            order: (p.stock, 0),
                            owner,
                            kind: crate::runtime::ReceiptKind::NotRoundLot,
                        });
                        continue;
                    }
                    // D3a-3 收口：卖出扣除后持仓归零=所有权已转移（挂单在
                    // 途）——session 条目保留（曾持有），组侧置曾持有位
                    // （观察面 held 集等价；undo 冲回——入账延后到借用
                    // 释放）。
                    let mut ever_flip: Option<bool> = None;
                    {
                        let slot = &mut acct.shares[p.stock as usize];
                        *slot -= p.qty;
                        let now_ever = *slot == 0;
                        let prev_ever = acct.ever_held[p.stock as usize];
                        if prev_ever != now_ever {
                            acct.ever_held[p.stock as usize] = now_ever;
                            ever_flip = Some(prev_ever);
                        }
                    }
                    acct.foreign_active[p.stock as usize] += 1;
                    // Sol 五审：在途卖余量镜像（全部卖单——公开持仓
                    // "在手+在途"口径；成交/退款实体驱动减）。
                    acct.pending_sell_qty[p.stock as usize] += p.qty;
                    self.push_undo(GroupUndo::Shares {
                        local: p.local,
                        stock: p.stock,
                        delta: -i128::from(p.qty),
                    });
                    self.push_undo(GroupUndo::ForeignActive {
                        local: p.local,
                        stock: p.stock,
                        delta: 1,
                    });
                    self.push_undo(GroupUndo::PendingSell {
                        local: p.local,
                        stock: p.stock,
                        delta: i128::from(p.qty),
                    });
                    if let Some(prev) = ever_flip {
                        self.push_undo(GroupUndo::EverHeld {
                            local: p.local,
                            stock: p.stock,
                            prev,
                        });
                    }
                    buffers[p.stock as usize].push(DeskIn::Place {
                        player_order: matches!(pending, Pending::ExternalOp(_)),
                        motive,
                        owner,
                        side: p.side,
                        price: p.routed,
                        qty: p.qty,
                        purse: 0,
                        #[cfg(feature = "simulation-diagnostics")]
                        source,
                    });
                    buffered += 1;
                }
            }
            if buffered >= self.chunk {
                ops_sent += flush_buffers(&mut buffers, desk_txs, tick, round, group, false)?;
                buffered = 0;
            }
        }
        // 外部定向撤单在下单 flush 之后（同批 Place+Cancel 的 desk 到达
        // 序——Cancel 晚于 Place 才能命中簿内单）。
        for (local, stock, serial) in std::mem::take(&mut external_cancel_buffer) {
            if !self.stock_is_open(stock)? {
                self.round_rejections.push(crate::runtime::DeskReceipt {
                    order: (stock, 0),
                    owner: (group, local),
                    kind: crate::runtime::ReceiptKind::ExchangeClosed,
                });
                continue;
            }
            buffers[stock as usize].push(DeskIn::Cancel {
                owner: (group, local),
                order: (stock, serial),
                #[cfg(feature = "simulation-diagnostics")]
                source: crate::runtime::diagnostics::OperationSource::PlayerExternal,
            });
        }
        #[cfg(test)]
        if let Some((from, to, witness, after_final_flush)) = self.misroute_ops_once_for_test.take()
        {
            if from == to || usize::from(from) >= buffers.len() || usize::from(to) >= buffers.len()
            {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: "测试错路由要求两个不同合法证券".to_owned(),
                });
            }
            let ops = std::mem::take(&mut buffers[usize::from(from)]);
            if ops.is_empty() {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: "测试错路由缺少真实非空最终缓冲，须缩小请求数或增大 chunk".to_owned(),
                });
            }
            witness
                .send(crate::runtime::protocol::MisroutedOpsForTest {
                    tick,
                    round,
                    source_stock: from,
                    target_stock: to,
                    ops: ops.clone(),
                    accounts: self.accounts.clone(),
                })
                .map_err(|_| RuntimeError::SendFailed {
                    detail: "测试错路由见证接收方已退出".to_owned(),
                })?;
            // 有界同步只固定目标故障前的真实发送因果；不能用 sleep 猜测另一组已发送。
            after_final_flush
                .recv_timeout(Duration::from_millis(1000))
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "测试错路由等待另一组 final-flush-sent 超过1000ms或断连：{error}"
                    ),
                })?;
            buffers[usize::from(to)].extend(ops);
        }
        #[cfg(test)]
        if let Some((stock, witness, after_final_flush)) = self.disconnected_flush_for_test.take() {
            let ops = buffers
                .get(usize::from(stock))
                .expect("测试断连证券索引合法");
            if ops.is_empty() {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: "测试断连缺少真实扣资后的非空最终缓冲".to_owned(),
                });
            }
            witness
                .send(crate::runtime::protocol::GroupFlushWitnessForTest {
                    tick,
                    round,
                    stock,
                    ops: ops.clone(),
                    accounts: self.accounts.clone(),
                })
                .map_err(|_| RuntimeError::SendFailed {
                    detail: "测试断连见证接收方已退出".to_owned(),
                })?;
            // 另一组先真实发齐 final，避免本组失败清场关闭其仍在使用的健康 sender。
            after_final_flush
                .recv_timeout(Duration::from_millis(1000))
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "测试断连等待另一组 final-flush-sent 超过1000ms或断连：{error}"
                    ),
                })?;
        }
        // 名册末尾：每股发 final_flush 空批作为本组本轮提交标记（可空）。
        ops_sent += flush_buffers(&mut buffers, desk_txs, tick, round, group, true)?;
        #[cfg(test)]
        if let Some(sent) = self.final_flush_sent_once_for_test.take() {
            sent.send(()).map_err(|_| RuntimeError::SendFailed {
                detail: "测试 final-flush-sent 接收方已退出".to_owned(),
            })?;
        }
        // P2-2（视图内生战役）跨轮保留机制：pending 在首轮构建时并入
        // dirty（消费一次、随 dirty 跨轮到 Seal——跨 Start 注入窗口语义
        // 保持）；dirty 在 Continue 轮间不清（清点在 Start）→ Seal 分片
        // 天然含全部轮的演进位。
        // P1-2（Sol 复核）：分片构建点自报告（决策相）迁移到 Seal
        //（apply_deferred 后——含清仓经历转移行），报告不再携带。
        let pending_belief = std::mem::take(&mut self.belief_pending_dirty);
        for local in pending_belief {
            if let Some(flag) = self.belief_dirty.get_mut(local as usize) {
                *flag = true;
            }
        }
        let report = GroupReport {
            #[cfg(test)]
            lifecycle_actions_for_test,
            #[cfg(feature = "simulation-diagnostics")]
            decision_traces: std::mem::take(&mut self.round_decision_traces),
            group,
            tick,
            round,
            ops_sent,
            skipped: self.skipped_orders,
            continuation,
            committed_hash: self.committed_hash,
            due_npcs,
            decide_calls,
            cancel_intents_skipped,
            // 组端业务拒绝（Sol 复审修复 2）：本轮排空上行——Abort 重跑
            // 时由校验路径重新产生（run_round 起点清零）。
            rejections: std::mem::take(&mut self.round_rejections),
        };
        up_tx
            .send(UpMsg::GroupReport(report))
            .map_err(|_| RuntimeError::SendFailed {
                detail: format!("组 {group} GroupReport 发送失败"),
            })
    }
}
