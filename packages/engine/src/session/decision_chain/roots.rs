//! 封存的 root 输入与单账户个人状态观察；不持有路由或可写 GameSession。

mod contrarian;

use super::*;

/// 同批 root 共享的只读事实；不包含市场簿、历史、个人状态 map 或委托游标。
/// D3a-2c 件2：组线程按 `capture` 同一字段面显式组装；投影来源须同源，包含组账户
/// 保真投影、构造期共享的 `CompanyReadFacts` 与 `PublicLibrary`、组内 `PlanBook`，以及
/// tick 推导和快照 `civil_date` 组成的时间面。组内派生与 session 版派生相等的红证可显红组装分叉。
/// 组内 `PlanBook` 此前为空簿，件4 起承载开仓产物；runtime 模式下 session plans 恒空。
pub(crate) struct RootReadContext {
    pub(crate) accounts: account_book::AccountBook,
    pub(crate) company_facts: std::sync::Arc<crate::company::CompanyReadFacts>,
    pub(crate) library: std::sync::Arc<crate::information::PublicLibrary>,
    pub(crate) plans: PlanBook,
    pub(crate) civil_date: crate::CivilDate,
    pub(crate) market_minute: u64,
    pub(crate) day: u32,
    pub(crate) information_anchors: std::sync::Arc<
        BTreeMap<StockId, crate::observation::information_clock::InformationTradingAnchor>,
    >,
}

impl RootReadContext {
    /// 组内账本可保留零股观察位，存档只保留正持仓。选股、保护集和真实经历
    /// 统一按含在途卖单的总股数判断，确保日终续跑时同一抽样落在同一股票。
    pub(crate) fn held_codes(&self, id: AccountId) -> BTreeSet<StockId> {
        self.accounts[&id]
            .positions()
            .iter()
            .filter_map(|(&code, position)| (position.qty() > 0).then_some(code))
            .collect()
    }

    /// 按数值 id 查询同批已验证的发行人事实。
    pub(in crate::session) fn issuer_of_stock(
        &self,
        id: StockId,
    ) -> Result<crate::company::CompanyId, crate::company::CompanyReadFactsError> {
        self.company_facts.issuer_of_stock(id)
    }

    /// 信念输入使用的发行人公开规格；与报表获知权限无关。
    pub(crate) fn company_spec(
        &self,
        company: &crate::company::CompanyId,
    ) -> Result<(crate::company::CompanyKind, u64), StepFatal> {
        self.company_facts
            .company_spec(company)
            .map_err(|error| StepFatal::InvariantViolation {
                description: error.to_string(),
                location: "decision_chain::root_company_spec".to_owned(),
            })
    }

    pub(crate) fn capture(session: &GameSession) -> Result<Self, StepFatal> {
        let accounts = session.state.accounts.clone();
        let company_facts =
            std::sync::Arc::new(session.state.company_read_facts().map_err(|error| {
                StepFatal::InvariantViolation {
                    description: error.to_string(),
                    location: "decision_chain::root_company_facts".to_owned(),
                }
            })?);
        Ok(Self {
            accounts,
            company_facts,
            library: session.state.library.clone(),
            plans: session.state.plans.clone(),
            civil_date: session.civil_date(),
            market_minute: session.current_market_minute(),
            day: session.state.day,
            information_anchors: session.prepare_information_anchors()?,
        })
    }

    fn institution_behavior(
        &self,
        id: AccountId,
        belief: &BeliefBook,
        code: &StockId,
        market: &MarketView,
        paused: Option<crate::plans::PauseReason>,
    ) -> crate::session::institutional_behavior::InstitutionBehavior {
        crate::session::institutional_behavior::assess_institution_behavior(
            belief
                .institution_policy()
                .expect("institution book has its frozen behavior policy"),
            belief.experience(),
            code,
            self.accounts[&id]
                .positions()
                .get(code)
                .and_then(crate::Position::cost_price),
            market.stocks[code].last_price,
            crate::experience::ExperienceMoment {
                civil_date: self.civil_date,
                market_minute: self.market_minute,
                trading_day: u64::from(self.day),
            },
            paused,
            if belief.institution_account_risk_paused() {
                Some(true)
            } else {
                belief.experience().peak_equity.map(|_| false)
            },
        )
        .unwrap_or_else(|error| panic!("institution {id:?} personal behavior failed: {error}"))
    }
    fn assess_candidates(
        &self,
        belief: &BeliefBook,
        info: &NpcObservationContext<'_, MarketView>,
        now: crate::calendar::CivilInstant,
        candidates: &BTreeSet<StockId>,
        price_paths: &BTreeMap<StockId, crate::observation::PricePathObservation>,
        technical: &BTreeMap<StockId, TechnicalObservation>,
    ) -> BTreeMap<StockId, CandidateAssessment> {
        let id = info.npc();
        let market_view = info.market();
        let weights = belief.analysis().weights();
        let mut out = BTreeMap::new();
        for code in candidates {
            let Some(view) = market_view.stocks.get(code) else {
                continue;
            };
            let mut signals = self
                .build_candidate_signals(
                    id,
                    belief,
                    code,
                    market_view,
                    CandidateObservations {
                        stock: view,
                        price_path: price_paths.get(code),
                        technical: technical.get(code),
                    },
                )
                .unwrap_or_else(|error| {
                    panic!("candidate signals failed for {id:?} {code:?}: {error}")
                });
            // 当机构持仓浮盈已显著超出个人止盈目标（experience_cost 升至 -10000）时，
            // 提升个人止盈纪律在混合评分中的有效权重，避免低目标价机构被顺势信号淹没而无法兑现。
            let effective_weights = if signals
                .experience
                .score()
                .is_some_and(|s| s.value() <= -10_000)
                && weights.experience_cost_bp() > 0
                && weights.experience_cost_bp() < 5_000
            {
                let boosted_exp = 5_000_i64;
                let other_raw = [
                    i64::from(weights.fundamental_bp()),
                    i64::from(weights.trend_bp()),
                    i64::from(weights.price_volume_bp()),
                    i64::from(weights.technical_bp()),
                ];
                let other_sum: i64 = other_raw.iter().sum();
                if other_sum > 0 {
                    let remain = 10_000 - boosted_exp;
                    let f = other_raw[0] * remain / other_sum;
                    let t = other_raw[1] * remain / other_sum;
                    let pv = other_raw[2] * remain / other_sum;
                    let tech = remain - f - t - pv;
                    crate::strategy::AnalysisWeights::new(f, t, pv, tech, boosted_exp)
                        .unwrap_or(weights)
                } else {
                    weights
                }
            } else {
                weights
            };
            if self.library.announcement_count() > 0 && weights.fundamental_bp() > 0 {
                let company = self.issuer_of_stock(*code).expect("已验证的机构候选发行人");
                income::personal_income(
                    info,
                    company,
                    now,
                    belief,
                    view.last_price,
                    &mut signals,
                    &effective_weights,
                );
            }
            let assessment = blend_candidate(&effective_weights, &signals);
            out.insert(*code, assessment);
        }
        out
    }
    pub(super) fn build_candidate_signals(
        &self,
        id: AccountId,
        belief: &BeliefBook,
        code: &StockId,
        market_view: &MarketView,
        observations: CandidateObservations<'_>,
    ) -> Result<CandidateSignals, CandidateError> {
        use crate::plans::{
            fundamental_signal, normalized_score, price_volume_signal, technical_signal,
        };
        let CandidateObservations {
            stock: view,
            price_path: path,
            technical,
        } = observations;
        let current = view.last_price;
        let fundamental = match belief.entry(code) {
            Some(entry) => fundamental_signal(current, &entry.valuation)?,
            None => {
                SignalContribution::unavailable(SignalUnavailableReason::FundamentalUnavailable)
            }
        };
        let no_return = crate::observation::HorizonReturn {
            requested_span: 0,
            available_span: 0,
            return_ratio: None,
        };
        let empty_path = crate::observation::PricePathObservation {
            one_minute: no_return,
            thirty_minute: no_return,
            intraday: no_return,
            five_day: no_return,
            twenty_day: no_return,
            one_hundred_twenty_day: no_return,
            two_hundred_fifty_day: no_return,
            prior_thirty_minute_range: None,
        };
        let path = path.unwrap_or(&empty_path);
        let thirty_bp = ratio_to_bp(path.thirty_minute.return_ratio);
        let five_day_bp = ratio_to_bp(path.five_day.return_ratio);
        let trend = contrarian::personal_trend(
            belief.profile(),
            belief
                .institution_policy()
                .expect("机构分析须有本人冻结的经历策略")
                .loss_response(),
            thirty_bp,
            five_day_bp,
        )?;
        let relative_volume_bp = view
            .relative_volume
            .is_finite()
            .then(|| ratio_to_bp(Some(view.relative_volume)))
            .flatten();
        let imbalance_bp = view
            .order_book_imbalance
            .is_finite()
            .then(|| ratio_to_bp(Some(view.order_book_imbalance)))
            .flatten();
        let imbalance_score = imbalance_bp
            .map(|bp| normalized_score(i64::from(bp), 10_000))
            .transpose()?;
        let price_volume = price_volume_signal(thirty_bp, relative_volume_bp, imbalance_score)?;
        let no_history = |required| crate::strategy::TechnicalError::InsufficientHistory {
            available: 0,
            required,
        };
        let unavailable_technical = TechnicalObservation {
            valid_sample_count: 0,
            sma20: Err(no_history(crate::strategy::SMA_SHORT_WINDOW)),
            sma60: Err(no_history(crate::strategy::SMA_LONG_WINDOW)),
            rsi14: Err(no_history(crate::strategy::RSI_WINDOW)),
            atr14: Err(no_history(crate::strategy::ATR_WINDOW)),
        };
        let technical_observation = technical.unwrap_or(&unavailable_technical);
        let technical = technical_signal(
            &technical_observation.sma20,
            &technical_observation.sma60,
            &technical_observation.rsi14,
        )?;
        let experience = self
            .institution_behavior(id, belief, code, market_view, None)
            .cost_signal;
        Ok(CandidateSignals {
            fundamental,
            trend,
            price_volume,
            technical,
            experience,
        })
    }
}

/// 仅暂存一个账户的个人工作，输出 typed 操作增项；不预先决定生命周期动作。
pub(crate) struct InstitutionDecisionRoot {
    account: AccountId,
    personal: PlanPersonalState,
}

impl InstitutionDecisionRoot {
    pub(crate) fn new(account: AccountId, personal: PlanPersonalState) -> Self {
        Self { account, personal }
    }

    pub(crate) fn observe(
        mut self,
        context: &RootReadContext,
        observation: &DecisionChainObservation,
    ) -> (
        AccountId,
        PlanPersonalState,
        PlanChainOperationBatch,
        PlanRootDiagnostics,
    ) {
        let mut operations = PlanChainOperationBatch::empty();
        let diagnostics = Self::observe_personal(
            context,
            self.account,
            &mut self.personal,
            &observation.market,
            &observation.paths,
            &observation.technical,
            observation.now,
            &observation.exposed,
            &context.plans,
            &mut operations,
        );
        (self.account, self.personal, operations, diagnostics)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe_personal(
        context: &RootReadContext,
        id: AccountId,
        personal: &mut PlanPersonalState,
        market_view: &MarketView,
        price_paths: &BTreeMap<StockId, crate::observation::PricePathObservation>,
        technical: &BTreeMap<StockId, TechnicalObservation>,
        now: crate::calendar::CivilInstant,
        exposed: &BTreeSet<StockId>,
        plans: &PlanBook,
        operations: &mut PlanChainOperationBatch,
    ) -> PlanRootDiagnostics {
        personal
            .belief
            .validate_information_anchors(|stock| context.information_anchors.get(&stock).copied())
            .unwrap_or_else(|error| panic!("root 个人信息时点验证失败：{error}"));
        let held = context.held_codes(id);
        let moment = crate::experience::ExperienceMoment {
            civil_date: context.civil_date,
            market_minute: context.market_minute,
            trading_day: u64::from(context.day),
        };
        operations.remember_existing_plans(plans.active_investor_plan_ids_for_account(id));
        // 股票簿可能已交给并行撮合线程；根观察只能读取它接受时固定的行情视图。
        let equity = context.accounts[&id]
            .positions()
            .iter()
            .try_fold(context.accounts[&id].cash(), |equity, (code, position)| {
                equity.add(
                    market_view.stocks[code]
                        .last_price
                        .mul_shares(position.qty())?,
                )
            })
            .unwrap_or_else(|error| panic!("institution own equity failed for {id:?}: {error}"));
        let institution_policy = *personal
            .belief
            .institution_policy()
            .expect("institution observation has a frozen policy");
        {
            let experience = personal.belief.experience_mut();
            if equity.cents() > 0 {
                experience.observe_equity(equity).unwrap_or_else(|error| {
                    panic!("institution equity memory failed for {id:?}: {error}")
                });
            }
            for code in &held {
                let price = market_view.stocks[code].last_price;
                if !experience.feedback.stocks.contains_key(code) {
                    // 开局分配的仓位只建立观察参照，不伪造买入订单或历史成交。
                    experience
                        .initialize_institutional_holding_dated(
                            code,
                            context.accounts[&id].positions()[code]
                                .cost_price()
                                .filter(|cost| cost.cents() > 0),
                            price,
                            moment,
                        )
                        .unwrap_or_else(|error| {
                            panic!("institution initial holding failed for {id:?}: {error}")
                        });
                } else {
                    crate::session::institutional_behavior::observe_institution_position(
                        experience,
                        code,
                        price,
                        moment,
                        &institution_policy,
                    )
                    .unwrap_or_else(|error| {
                        panic!("institution own position observation failed for {id:?}: {error}")
                    });
                }
            }
            experience.prune_watchlist(&held);
        }
        crate::session::institutional_behavior::observe_institution_account_risk(
            &mut personal.belief,
            equity,
            moment,
        )
        .unwrap_or_else(|error| {
            panic!("institution account risk observation failed for {id:?}: {error}")
        });

        // 1. 个体发现（消费注意力个体流；接受即写入关注列表）。
        let protected: BTreeSet<StockId> = held
            .iter()
            .cloned()
            .chain(plans.active_investor_codes(id).cloned())
            .collect();
        let watchlist = &mut personal.watchlist;
        watchlist.prune(&protected);
        let discovered =
            personal
                .attention
                .sample_discovery_stock(market_view, &held, watchlist, exposed);
        let market_minute = context.market_minute;
        if let Some(code) = &discovered {
            watchlist
                .record_attention(code, market_minute, market_minute)
                .unwrap_or_else(|error| {
                    panic!("watchlist attention failed for {id:?} {code:?}: {error}")
                });
        }

        // 原持仓与信念条目消失后，活动计划仍须进入本人的候选集，保留复核与委托观察。
        let candidates = root_candidate_codes(id, &held, watchlist, plans, discovered);
        for code in &candidates {
            personal
                .price_memory
                .observe_price(
                    code,
                    market_view
                        .stocks
                        .get(code)
                        .unwrap_or_else(|| panic!("root candidate {code:?} has no market view"))
                        .last_price,
                    market_minute,
                )
                .unwrap_or_else(|error| {
                    panic!("price-memory observation failed for {id:?} {code:?}: {error}")
                });
        }

        // 2. 公共曝光 → 显式获知（最新定期报告留下 id 供信念更新）。
        #[cfg(feature = "simulation-diagnostics")]
        let mut causal_facts =
            vec![crate::diagnostics::causal::CausalFactKind::Decision { account: id }];
        let mut new_reports: Vec<(StockId, PublicationId)> = Vec::new();
        let mut credit_defaults = Vec::new();
        let mut corrections = Vec::new();
        for code in &candidates {
            let company_id = context
                .issuer_of_stock(*code)
                .unwrap_or_else(|error| panic!("root 候选发行人读取失败：{error}"));
            for publication_id in
                personal
                    .information
                    .unread_candidates(&context.library, &company_id, now)
            {
                personal
                    .information
                    .record_acquisition(id, &context.library, publication_id, now)
                    .unwrap_or_else(|error| {
                        panic!(
                            "acquisition failed for account {id:?} publication {publication_id:?}: {error}"
                        )
                    });
                let is_report = context
                    .library
                    .report(publication_id, now)
                    .map(|report| {
                        matches!(
                            report.reports.kind,
                            crate::accounting::reports::ReportKind::Annual
                                | crate::accounting::reports::ReportKind::Quarter
                                | crate::accounting::reports::ReportKind::HalfYear
                                | crate::accounting::reports::ReportKind::Monthly
                        )
                    })
                    .unwrap_or(false);
                #[cfg(feature = "simulation-diagnostics")]
                {
                    let published = context
                        .library
                        .report(publication_id, now)
                        .map(|report| report.published_at)
                        .or_else(|_| {
                            context
                                .library
                                .announcement(publication_id, now)
                                .map(|announcement| announcement.published_at)
                        })
                        .expect("successful acquisition resolves a public publication");
                    causal_facts.push(crate::diagnostics::causal::CausalFactKind::Acquisition {
                        account: id,
                        company: company_id.clone(),
                        publication: u64::from(publication_id.value()),
                        published,
                        acquired: now,
                    });
                }
                if is_report {
                    if matches!(
                        context
                            .library
                            .report(publication_id, now)
                            .expect("刚获知报告可读取")
                            .origin,
                        crate::information::PublicationOrigin::Correction
                    ) {
                        corrections.push((*code, publication_id));
                    }
                    if let Some((_, latest)) =
                        new_reports.iter_mut().find(|(stock, _)| stock == code)
                    {
                        let report = context
                            .library
                            .report(publication_id, now)
                            .expect("acquired report exists");
                        let prior = context
                            .library
                            .report(*latest, now)
                            .expect("acquired report exists");
                        if crate::strategy::own_known_report_priority(report)
                            > crate::strategy::own_known_report_priority(prior)
                        {
                            *latest = publication_id;
                        }
                    } else {
                        new_reports.push((*code, publication_id));
                    }
                } else if let Some(cause) = crate::session::notices::credit_default_cause(
                    &context.library,
                    publication_id,
                    now,
                )
                .expect("刚获知公告可读取")
                {
                    credit_defaults.push((*code, cause));
                }
            }
        }

        // 3. 信念更新（新材料/到期 cause；估值不可用由条目自身承载）。
        // 借用纪律：观察上下文与发行人输入先装配（局部值），再独占借用信念簿
        //（information/library 只读借用与 belief 可变借用是不同字段）。
        let ctx =
            NpcObservationContext::new(id, &personal.information, &context.library, market_view)
                .unwrap_or_else(|error| panic!("observation context failed for {id:?}: {error}"));
        let issuer_inputs: Vec<(StockId, BeliefInputs<'_, MarketView>)> = candidates
            .iter()
            .map(|code| {
                let company = context
                    .issuer_of_stock(*code)
                    .unwrap_or_else(|error| panic!("root 信念发行人读取失败：{error}"));
                let (kind, issued_shares) = context
                    .company_spec(&company)
                    .unwrap_or_else(|error| panic!("发行人 {company:?} 规格读取失败：{error}"));
                (
                    *code,
                    BeliefInputs {
                        ctx: &ctx,
                        company,
                        kind,
                        total_issued_shares: issued_shares,
                        as_of_anchor: *context
                            .information_anchors
                            .get(code)
                            .expect("完整目录的本人信息锚必须存在"),
                    },
                )
            })
            .collect();
        {
            let belief = &mut personal.belief;
            for (code, publication_id) in &mut new_reports {
                let Some((_, inputs)) = issuer_inputs
                    .iter()
                    .find(|(candidate, _)| candidate == &*code)
                else {
                    panic!("periodic report for {code:?} must have issuer inputs");
                };
                *publication_id = crate::strategy::preferred_own_report(&ctx, &inputs.company)
                    .unwrap_or_else(|error| {
                        panic!("report selection failed for {id:?} {code:?}: {error}")
                    })
                    .expect("newly acquired report has an own-known candidate");
                belief
                    .apply_cause(
                        code,
                        crate::session::notices::material_cause(
                            &context.library,
                            *publication_id,
                            now,
                        )
                        .expect("刚获知报告可读取"),
                        inputs,
                    )
                    .unwrap_or_else(|error| {
                        panic!("belief update failed for {id:?} {code:?}: {error}")
                    });
            }
            for (code, report) in corrections {
                let (_, inputs) = issuer_inputs
                    .iter()
                    .find(|(candidate, _)| candidate == &code)
                    .expect("更正发行人输入存在");
                belief
                    .apply_cause(&code, BeliefCause::Correction { report }, inputs)
                    .unwrap_or_else(|error| {
                        panic!("correction update failed for {id:?} {code:?}: {error}")
                    });
            }
            for (code, cause) in credit_defaults {
                let (_, inputs) = issuer_inputs
                    .iter()
                    .find(|(candidate, _)| candidate == &code)
                    .expect("公告发行人输入存在");
                if belief.entry(&code).is_some() {
                    belief
                        .apply_cause(&code, cause, inputs)
                        .unwrap_or_else(|error| {
                            panic!("credit default update failed for {id:?} {code:?}: {error}")
                        });
                }
            }
            for (code, inputs) in &issuer_inputs {
                let Some(entry) = belief.entry(code) else {
                    continue;
                };
                let remaining =
                    crate::observation::information_clock::information_horizon_remaining(
                        entry.anchor,
                        entry.horizon_trading_days,
                        inputs.as_of_anchor,
                    )
                    .expect("整本信念已验证时点与正 horizon");
                if remaining == 0 {
                    belief
                        .apply_cause(code, BeliefCause::HorizonExpired, inputs)
                        .unwrap_or_else(|error| {
                            panic!("belief horizon expiry failed for {id:?} {code:?}: {error}")
                        });
                }
            }
        }

        // 先形成或更新本人信念，再按本次真实失败订单调整信心；新阅读不会吞掉受挫事件。
        apply_institution_experience_feedback(&mut personal.belief, &context.information_anchors);

        // 4–5. 混合分析与方向迟滞 聚合 + 计划生命周期。
        let assessments = context.assess_candidates(
            &personal.belief,
            &ctx,
            now,
            &candidates,
            price_paths,
            technical,
        );
        for code in &candidates {
            personal
                .price_memory
                .record_public_history_read(code, market_minute, &mut personal.history_reads)
                .unwrap_or_else(|error| {
                    panic!("institution history read failed for {id:?} {code:?}: {error}")
                });
        }
        operations.push_lifecycle(id, assessments, market_view.clone());

        // 6–8. 预算/紧迫度/报价/执行（覆盖账户全部活跃计划，含既有）。
        operations.push_account_execution(id, market_view.clone());

        #[cfg(feature = "simulation-diagnostics")]
        return PlanRootDiagnostics {
            facts: causal_facts,
            reports: new_reports,
            candidates,
        };
        #[cfg(not(feature = "simulation-diagnostics"))]
        PlanRootDiagnostics
    }
}
