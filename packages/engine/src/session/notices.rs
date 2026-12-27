use super::*;
use crate::calendar::{CivilDateError, CivilInstant};
use crate::compute::parallel::*;
use crate::error::ValidationFault;
use crate::information::{
    AcquiredKind, NpcInformationState, NpcObservationContext, PublicLibrary, PublicationId,
    PublicationOrigin,
};
use crate::strategy::{BeliefBook, BeliefCause, BeliefInputs};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub enum NpcInformationCadence {
    Immediate,
    Daily { checks: u8 },
    EveryDays { days: u16 },
    Monthly,
}

impl NpcInformationCadence {
    pub(super) fn for_profile(
        profile: &crate::strategy::StrategyProfile,
        account: AccountId,
    ) -> Self {
        use crate::strategy::{RetailStyle, StrategyProfile};
        match profile {
            StrategyProfile::Institution(_) | StrategyProfile::Hot(_) => Self::Immediate,
            StrategyProfile::Retail(RetailStyle::Momentum | RetailStyle::Panic) => Self::Immediate,
            StrategyProfile::Retail(RetailStyle::Dormant) => {
                if account.0.is_multiple_of(2) {
                    Self::Monthly
                } else {
                    Self::EveryDays { days: 7 }
                }
            }
            StrategyProfile::Retail(RetailStyle::LongTerm) => Self::EveryDays {
                days: 1 + (account.0 % 5) as u16,
            },
            StrategyProfile::Retail(_) => Self::Daily {
                checks: 1 + (account.0 % 2) as u8,
            },
        }
    }

    /// 仅错开跨日检查的首个日期，沿用账户原有频率和午夜起点。
    /// 独立流只在建局抽样，恢复沿用已存的 cadence 和下次检查时点。
    pub(super) fn initial_schedule(
        profile: &crate::strategy::StrategyProfile,
        seed: u64,
        account: AccountId,
        start: crate::CivilDate,
    ) -> Result<(Self, CivilInstant), CivilDateError> {
        let cadence = Self::for_profile(profile, account);
        let midnight = CivilInstant::new(start, 0)?;
        if matches!(
            cadence,
            Self::Immediate | Self::Daily { .. } | Self::EveryDays { days: 1 }
        ) {
            return Ok((cadence, midnight));
        }
        // 自然月按真实周期抽取偏移，闰年和月末截短规则与后续检查相同。
        let end = cadence.next_after(midnight)?.date();
        let span = u32::try_from(end.days_since(start)).expect("跨日首检周期为正");
        let mut rng = SplitMix64::new(decision_chain::derived_stream(
            seed,
            "information-check",
            account,
        ));
        let mut date = start;
        for _ in 0..rng.next_range_u32(0, span) {
            date = date.next()?;
        }
        Ok((cadence, CivilInstant::new(date, 0)?))
    }

    pub(super) fn validate(self) -> Result<(), String> {
        match self {
            Self::Daily { checks } if !(1..=2).contains(&checks) => {
                Err("Daily checks 必须为1或2".into())
            }
            Self::EveryDays { days: 0 } => Err("EveryDays days 必须为正数".into()),
            _ => Ok(()),
        }
    }

    fn next_after(self, now: CivilInstant) -> Result<CivilInstant, CivilDateError> {
        let seconds = match self {
            Self::Immediate => return Ok(now),
            Self::Daily { checks: 2 } => {
                if now.second_of_day() < 9 * 3600 {
                    return CivilInstant::new(now.date(), 9 * 3600);
                }
                if now.second_of_day() < 18 * 3600 {
                    return CivilInstant::new(now.date(), 18 * 3600);
                }
                return CivilInstant::new(now.date().next()?, 9 * 3600);
            }
            Self::Daily { .. } => return CivilInstant::new(now.date().next()?, 18 * 3600),
            Self::EveryDays { days } => u32::from(days) * 86400,
            Self::Monthly => {
                let date = now.date();
                let (year, month) = if date.month() == 12 {
                    (date.year() + 1, 1)
                } else {
                    (date.year(), date.month() + 1)
                };
                let first = crate::CivilDate::from_ymd(year, month, 1)?;
                let after = if month == 12 {
                    crate::CivilDate::from_ymd(year + 1, 1, 1)?
                } else {
                    crate::CivilDate::from_ymd(year, month + 1, 1)?
                };
                let last_day = after.prev()?.day();
                return CivilInstant::new(
                    crate::CivilDate::from_ymd(
                        first.year(),
                        first.month(),
                        date.day().min(last_day),
                    )?,
                    now.second_of_day(),
                );
            }
        };
        let total = now.second_of_day() + seconds;
        let mut date = now.date();
        for _ in 0..total / 86400 {
            date = date.next()?;
        }
        CivilInstant::new(date, total % 86400)
    }
}

impl NpcAttentionState {
    pub(crate) fn information_check_due(&self, now: CivilInstant) -> bool {
        self.information_cadence == NpcInformationCadence::Immediate
            || now >= self.next_information_check
    }

    pub(super) fn record_information_check(
        &mut self,
        now: CivilInstant,
    ) -> Result<(), CivilDateError> {
        #[cfg(test)]
        eprintln!(
            "PROBE info-check now={:?} cadence={:?}",
            now, self.information_cadence
        );
        self.next_information_check = self.information_cadence.next_after(now)?;
        Ok(())
    }
}

/// 单次信息投递读取的固定公开事实；保留逐股时点、发行人来源与个人可见市场面。
pub(crate) struct InformationDeliveryContext<'a> {
    pub(crate) id: AccountId,
    pub(crate) now: CivilInstant,
    pub(crate) as_of_anchor: &'a dyn Fn(
        StockId,
    ) -> Option<
        crate::observation::information_clock::InformationTradingAnchor,
    >,
    pub(crate) codes: BTreeSet<StockId>,
    pub(crate) issuer_of_stock: &'a dyn Fn(StockId) -> Option<crate::company::CompanyId>,
    // 发行人 spec 快照查表；组内以快照承载，session 闭包经 operations.company().spec() 等价供数。
    pub(crate) company_spec:
        &'a dyn Fn(&crate::company::CompanyId) -> Option<(crate::company::CompanyKind, u64)>,
    pub(crate) library: &'a crate::information::PublicLibrary,
    pub(crate) market: &'a crate::strategy::MarketView,
}

/// 本人信息与信念状态在同一投递事务中的只读输入。
pub(crate) struct InformationDeliveryState<'a> {
    pub(crate) attention: &'a crate::session::attention::NpcAttentionState,
    pub(crate) information: &'a NpcInformationState,
    pub(crate) belief: &'a BeliefBook,
}

/// D3a-2b Belief-1b 提取：单 NPC 信息投递更新（纯函数——组线程与
/// session 侧同输入同演进的等价基座；fault 码与原内联实现逐字一致）。
pub(crate) fn deliver_information_for_npc(
    context: InformationDeliveryContext<'_>,
    state: InformationDeliveryState<'_>,
) -> Result<
    Option<(
        AccountId,
        NpcInformationState,
        BeliefBook,
        crate::session::attention::NpcAttentionState,
    )>,
    SessionError,
> {
    let InformationDeliveryContext {
        id,
        now,
        as_of_anchor,
        codes,
        issuer_of_stock,
        company_spec,
        library,
        market,
    } = context;
    let InformationDeliveryState {
        attention: attention_in,
        information: information_in,
        belief: belief_in,
    } = state;
    belief_in
        .validate_information_anchors(as_of_anchor)
        .map_err(|error| {
            SessionError::Step(crate::session::StepFatal::InvariantViolation {
                location: "deliver_information_for_npc".into(),
                description: format!("信息投递锚校验失败：account={id:?}，{error}"),
            })
        })?;
    let mut attention = attention_in.clone();
    if !attention.information_check_due(now) {
        return Ok(None);
    }
    let mut information = information_in.clone();
    let mut belief = belief_in.clone();
    for code in &codes {
        let missing = |description| {
            SessionError::Step(crate::session::StepFatal::InvariantViolation {
                description,
                location: "deliver_information_for_npc".into(),
            })
        };
        let company = issuer_of_stock(*code)
            .ok_or_else(|| missing(format!("信息投递缺发行人：stock={code:?}")))?;
        let anchor = as_of_anchor(*code)
            .ok_or_else(|| missing(format!("信息投递缺逐股 anchor：stock={code:?}")))?;
        let mut new_reports = false;
        let mut corrections = Vec::new();
        let mut defaults = Vec::new();
        for publication in information.unread_candidates(library, &company, now) {
            information
                .record_acquisition(id, library, publication, now)
                .map_err(|_error| {
                    // fault1200: NPC 公告送达（信息获取登记）失败。
                    // ctx[0] = 账户 id；槽1 待 C 批数值化（原文本为内层 AcquisitionError 文本）。
                    SessionError::InvalidSave(ValidationFault::new(1200, vec![id.0, 0]))
                })?;
            match information
                .records_for_company(&company)
                .iter()
                .find(|record| record.id == publication)
                .expect("刚登记的本人材料存在")
                .kind
            {
                AcquiredKind::Report => {
                    new_reports = true;
                    if matches!(
                        library
                            .report(publication, now)
                            .expect("刚获知报告可读取")
                            .origin,
                        PublicationOrigin::Correction
                    ) {
                        corrections.push(publication);
                    }
                }
                AcquiredKind::Announcement => {
                    if let Some(cause) = credit_default_cause(library, publication, now)
                        .map_err(|error| SessionError::Information(Box::new(error)))?
                    {
                        defaults.push(cause);
                    }
                }
            }
        }
        let ctx =
            NpcObservationContext::new(id, &information, library, &market).map_err(|_error| {
                // fault1201: NPC 观察上下文构造失败。槽0 待 C 批数值化（原文本为内层错误文本）。
                SessionError::InvalidSave(ValidationFault::new(1201, vec![0]))
            })?;
        let (spec_kind, spec_issued) = company_spec(&company)
            .ok_or_else(|| missing(format!("信息投递缺发行人共同配置：company={company:?}")))?;
        let inputs = BeliefInputs {
            ctx: &ctx,
            company,
            kind: spec_kind,
            total_issued_shares: spec_issued,
            as_of_anchor: anchor,
        };
        if new_reports {
            let report = crate::strategy::preferred_own_report(&ctx, &company)
                .map_err(|_error| {
                    // fault1202: NPC 无本人已获知的定期报告可选（公告重估取材失败）。
                    // 槽0 待 C 批数值化（原文本为内层 BeliefError 文本）。
                    SessionError::InvalidSave(ValidationFault::new(1202, vec![0]))
                })?
                .expect("新获知报告存在");
            belief
                .apply_cause(
                    code,
                    material_cause(library, report, now)
                        .map_err(|error| SessionError::Information(Box::new(error)))?,
                    &inputs,
                )
                .map_err(|_error| {
                    // fault1203: NPC 新公告重估失败。ctx[0] = 账户 id，
                    // ctx[1] = StockId；槽2 待 C 批数值化（原文本为内层 BeliefError 文本，
                    // 如 NoOwnAnnualMaterial 的 "no own-known annual material"）。
                    SessionError::InvalidSave(ValidationFault::new(
                        1203,
                        vec![id.0, u64::from(code.0), 0],
                    ))
                })?;
        }
        for report in corrections {
            // fault1204: NPC 更正公告重估失败。槽0 待 C 批数值化（原文本为内层 BeliefError 文本）。
            belief
                .apply_cause(code, BeliefCause::Correction { report }, &inputs)
                .map_err(|_error| SessionError::InvalidSave(ValidationFault::new(1204, vec![0])))?;
        }
        for cause in defaults {
            if belief.entry(code).is_some() {
                // fault1205: NPC 违约公告重估失败。槽0 待 C 批数值化（原文本为内层 BeliefError 文本）。
                belief.apply_cause(code, cause, &inputs).map_err(|_error| {
                    SessionError::InvalidSave(ValidationFault::new(1205, vec![0]))
                })?;
            }
        }
    }
    attention.record_information_check(now).map_err(|_error| {
        // fault1206: NPC 信息检查节奏推进失败（CivilDateError）。
        // 槽0 待 C 批数值化（原文本为内层 CivilDateError 文本）。
        SessionError::InvalidSave(ValidationFault::new(1206, vec![0]))
    })?;
    Ok::<_, SessionError>(Some((id, information, belief, attention)))
}

pub(super) fn material_cause(
    library: &PublicLibrary,
    report: PublicationId,
    now: CivilInstant,
) -> Result<BeliefCause, crate::information::InformationError> {
    Ok(
        if matches!(
            library.report(report, now)?.origin,
            PublicationOrigin::Correction
        ) {
            BeliefCause::Correction { report }
        } else {
            BeliefCause::NewMaterial { report }
        },
    )
}

pub(super) fn credit_default_cause(
    library: &PublicLibrary,
    id: PublicationId,
    now: CivilInstant,
) -> Result<Option<BeliefCause>, crate::information::InformationError> {
    let announcement = library.announcement(id, now)?;
    Ok(matches!(
        announcement.content,
        crate::information::AnnouncementContent::Shock(crate::information::AnnouncedEvent {
            kind: crate::company::ShockKind::PaymentFailure {
                obligation_status:
                    crate::company::events::PaymentObligationStatus::ContractualOverdue,
                ..
            },
            ..
        })
    )
    .then_some(BeliefCause::CreditDefault { announcement: id }))
}

impl GameSession {
    /// 不克隆全 attention 表的 cadence 到期判据；供恢复/稀疏路径使用。
    pub(crate) fn has_due_non_immediate_information_check(&self, now: CivilInstant) -> bool {
        self.state.npc_attention.values().any(|attention| {
            attention.information_cadence != NpcInformationCadence::Immediate
                && attention.information_check_due(now)
        })
    }

    pub(crate) fn information_check_floor(&self) -> Option<CivilInstant> {
        self.information_check_floor
    }

    pub(crate) fn set_information_check_floor(&mut self, floor: Option<CivilInstant>) {
        self.information_check_floor = floor;
    }

    /// 没有非即时 cadence 账户时使用的远期哨兵，避免每拍重复扫描。
    pub(crate) fn no_information_check_instant() -> CivilInstant {
        CivilInstant::new(
            crate::calendar::CivilDate::from_ymd(2199, 12, 31).unwrap(),
            86_399,
        )
        .unwrap()
    }

    /// 重算非即时 cadence 的最近到期时点；只在缓存缺失或已跨过时点后调用。
    pub(crate) fn scan_information_check_floor(&self) -> Option<CivilInstant> {
        Some(
            self.state
                .npc_attention
                .values()
                .filter(|attention| {
                    attention.information_cadence != NpcInformationCadence::Immediate
                })
                .map(|attention| attention.next_information_check)
                .min()
                .unwrap_or_else(Self::no_information_check_instant),
        )
    }
    #[cfg(test)]
    pub(super) fn deliver_public_information(
        &mut self,
        now: CivilInstant,
    ) -> Result<(), SessionError> {
        let anchors = self.prepare_information_anchors()?;
        self.deliver_public_information_with_anchors(now, &anchors)
    }

    /// civil 日结在推进时钟前捕获同源 anchor；旧日披露不得按次日重算。
    pub(super) fn deliver_public_information_with_anchors(
        &mut self,
        now: CivilInstant,
        anchors: &BTreeMap<
            StockId,
            crate::observation::information_clock::InformationTradingAnchor,
        >,
    ) -> Result<(), SessionError> {
        // Belief-1b·下 权威调和：runtime 驱动器在位时投递计算下沉组内
        //（驱动器在日结编排后稀疏下行——见 RuntimeDriver::deliver_
        // information）；session 侧停跑防双权威漂移。旧管线（无驱动器）
        // 路径不变。Sol 六审段 1.3（weekend_publish）：门改判 state 的
        // runtime_information_authority（随克隆链走）——此前判
        // self.runtime_driver，而 clone_for_tick_shadow 把驱动器置
        // None，使自然日 candidate 内误走旧管线全量投递（休市日
        // 零市场副作用的 attention 面漂移显红）。
        if self.state.runtime_information_authority
            && !self.has_current_external_runtime_authority()
        {
            return Ok(());
        }
        let market = self.build_market_view();
        let company_facts = self.runtime_company_read_facts()?;
        let ids: Vec<_> = self.state.belief_participants.keys().copied().collect();
        let compute = self.compute.clone();
        let results = compute.parallel(|| {
            compute.record(crate::compute::ComputeWork::DayEndDeliver);
            ids.into_par_iter()
                .map(|id| {
                    let attention = &self.state.npc_attention[&id];
                    let participant = &self.state.belief_participants[&id];
                    let mut codes: BTreeSet<_> = self.state.accounts[&id]
                        .positions()
                        .keys()
                        .cloned()
                        .collect();
                    codes.extend(participant.watchlist().stocks.keys().cloned());
                    codes.extend(self.state.plans.active_investor_codes(id).cloned());
                    let issuer_of = |code: StockId| company_facts.issuer_of_stock(code).ok();
                    let as_of_anchor = |stock| anchors.get(&stock).copied();
                    let company_spec = |company: &crate::company::CompanyId| {
                        company_facts.company_spec(company).ok()
                    };
                    deliver_information_for_npc(
                        InformationDeliveryContext {
                            id,
                            now,
                            as_of_anchor: &as_of_anchor,
                            codes,
                            issuer_of_stock: &issuer_of,
                            company_spec: &company_spec,
                            library: self.state.library.as_ref(),
                            market: &market,
                        },
                        InformationDeliveryState {
                            attention,
                            information: participant.information(),
                            belief: participant.belief(),
                        },
                    )
                })
                .collect::<Vec<_>>()
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
        })?;
        let mut updated = false;
        for result in results.into_iter().flatten() {
            updated = true;
            let (id, information, belief, attention) = result;
            #[cfg(feature = "simulation-diagnostics")]
            {
                let mut facts = Vec::new();
                for (company, records) in information.companies() {
                    for record in records {
                        if self.state.belief_participants[&id]
                            .information()
                            .observed_at_of(record.id)
                            .is_some()
                        {
                            continue;
                        }
                        let published = match record.kind {
                            AcquiredKind::Report => {
                                self.state
                                    .library
                                    .report(record.id, now)
                                    .expect("正式获知报告存在")
                                    .published_at
                            }
                            AcquiredKind::Announcement => {
                                self.state
                                    .library
                                    .announcement(record.id, now)
                                    .expect("正式获知公告存在")
                                    .published_at
                            }
                        };
                        facts.push(crate::diagnostics::causal::CausalFactKind::Acquisition {
                            account: id,
                            company: *company,
                            publication: u64::from(record.id.value()),
                            published,
                            acquired: now,
                        });
                    }
                }
                let mut time = self.causal_static_time()?;
                time.civil = now;
                for fact in facts {
                    self.causal_record_at(time, fact)?;
                }
            }
            self.state
                .belief_participants
                .get_mut(&id)
                .expect("本人状态仍存在")
                .install_information_update(information, belief);
            *self
                .state
                .npc_attention
                .get_mut(&id)
                .expect("本人注意力仍存在") = attention;
        }
        if updated {
            self.information_check_floor = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disclosure_on_first_closed_day_keeps_no_prior_anchor_after_civil_advance() {
        let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
        setup.start_date = crate::CivilDate::from_ymd(2030, 1, 1).unwrap();
        let mut session = GameSession::new(setup, 42).unwrap();
        let id = AccountId(1);
        let stock = StockId(0);
        session
            .state
            .belief_participants
            .get_mut(&id)
            .unwrap()
            .watchlist_mut()
            .record_attention(&stock, 0, 0)
            .unwrap();
        let report = session.end_civil_day().unwrap();
        assert_eq!(session.civil_date(), report.settled_date.next().unwrap());
        let entry = session.state.belief_participants[&id]
            .belief()
            .entry(&stock)
            .expect("真实披露获取必须产生非空信念");
        assert_eq!(
            entry.anchor,
            crate::observation::information_clock::InformationTradingAnchor::NoPriorSession
        );
        assert_eq!(
            entry.last_cause.as_ref().unwrap().as_of_anchor,
            entry.anchor
        );
    }

    #[test]
    fn day_end_information_subscription_requires_current_holding_watchlist_or_active_plan() {
        for qualification in ["faded", "held", "watched", "active_plan"] {
            let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
            setup.stocks[0].float_shares = if qualification == "held" { 100 } else { 0 };
            setup.start_date = crate::CivilDate::from_ymd(2030, 1, 5).unwrap();
            let mut session = GameSession::new(setup, 42).unwrap();
            let account = AccountId(1);
            let code = StockId(0);
            let company = session.state.issuer_of_stock(code).unwrap();
            session
                .state
                .belief_participants
                .get_mut(&account)
                .unwrap()
                .watchlist_mut()
                .record_attention(&code, 0, 0)
                .unwrap();
            session
                .deliver_public_information(session.observation_civil_instant())
                .unwrap();
            let old_belief = session.state.belief_participants[&account]
                .belief()
                .entry(&code)
                .unwrap()
                .clone();
            let old_information = session.state.belief_participants[&account]
                .information()
                .clone();
            if qualification != "watched" {
                session
                    .state
                    .belief_participants
                    .get_mut(&account)
                    .unwrap()
                    .watchlist_mut()
                    .stocks
                    .remove(&code);
            }
            if qualification == "active_plan" {
                session
                    .state
                    .plans
                    .create(crate::plans::PlanOpen {
                        account,
                        code,
                        direction: Side::Buy,
                        target: crate::plans::PlanTarget::ShareCount(100),
                        opinion: crate::plans::PlanOpinion {
                            signal_score_bp: 8000,
                            source: crate::plans::OpinionSource::Blended,
                        },
                        confidence_bp: 6000,
                        urgency: crate::plans::Urgency::Patient,
                        horizon_trading_days: 20,
                        created_trading_day: 0,
                    })
                    .unwrap();
            }
            match qualification {
                "held" => assert_eq!(
                    session.state.accounts[&account]
                        .position(&code)
                        .unwrap()
                        .qty(),
                    100
                ),
                "watched" => assert!(session.state.belief_participants[&account]
                    .watchlist()
                    .stock(&code)
                    .is_some()),
                "active_plan" => assert!(session
                    .state
                    .plans
                    .active_investor_plan(account, &code)
                    .is_some()),
                "faded" => {
                    assert!(!session.state.accounts[&account]
                        .positions()
                        .contains_key(&code));
                    assert!(session.state.belief_participants[&account]
                        .watchlist()
                        .stock(&code)
                        .is_none());
                    assert!(session
                        .state
                        .plans
                        .active_investor_plan(account, &code)
                        .is_none());
                }
                _ => unreachable!(),
            }
            let date = session.civil_date();
            std::sync::Arc::make_mut(
                &mut session
                    .state
                    .companies
                    .legacy_mut()
                    .expect("此调用仅用于 Legacy 公司状态")
                    .operations,
            )
            .apply_company_shock(
                &company,
                crate::company::ActiveShock {
                    kind: crate::company::ShockKind::ContractWon,
                    amplitude_bp: 500,
                    starts_on: date,
                    expires_on: date.next().unwrap(),
                },
            )
            .unwrap();
            let day_end = session.end_civil_day().unwrap();
            let publication = day_end
                .events
                .iter()
                .find_map(|event| {
                    let Event::CompanyDisclosurePublished {
                        publication_id,
                        company: issuer,
                        kind: CompanyDisclosureKind::Announcement,
                        ..
                    } = event
                    else {
                        return None;
                    };
                    let announcement = session
                        .state
                        .library
                        .announcement(*publication_id, day_end.disclosure_instant)
                        .unwrap();
                    (issuer == &company
                        && matches!(
                            announcement.content,
                            crate::information::AnnouncementContent::Shock(
                                crate::information::AnnouncedEvent {
                                    kind: crate::company::ShockKind::ContractWon,
                                    ..
                                }
                            )
                        ))
                    .then_some(*publication_id)
                })
                .expect("真实日终经营公告必须已公开");
            let participant = &session.state.belief_participants[&account];
            if qualification == "faded" {
                assert!(!session.state.accounts[&account]
                    .positions()
                    .contains_key(&code));
                assert!(participant.watchlist().stock(&code).is_none());
                assert!(session
                    .state
                    .plans
                    .active_investor_plan(account, &code)
                    .is_none());
                assert_eq!(
                    participant.information().observed_at_of(publication),
                    None,
                    "历史belief不能恢复已经淡出的订阅资格"
                );
                assert_eq!(participant.information().save(), old_information.save());
                assert_eq!(participant.belief().entry(&code), Some(&old_belief));
            } else {
                assert_eq!(
                    participant.information().observed_at_of(publication),
                    Some(day_end.disclosure_instant),
                    "有效订阅资格 {qualification} 必须继续接收相关公开公告"
                );
                assert!(participant.belief().entry(&code).is_some());
            }
            let saved = session.save().unwrap();
            let restored = GameSession::restore(&saved).unwrap();
            assert_eq!(
                restored.state.belief_participants[&account]
                    .information()
                    .save(),
                participant.information().save()
            );
            assert_eq!(
                restored.state.belief_participants[&account].belief(),
                participant.belief()
            );
        }
    }

    #[test]
    fn initial_schedule_only_shifts_multiday_dates_and_keeps_account_cadence() {
        use crate::strategy::{RetailStyle, StrategyProfile};
        use NpcInformationCadence::{Daily, EveryDays, Immediate, Monthly};
        let start = crate::CivilDate::from_ymd(2032, 1, 31).unwrap();
        let midnight = CivilInstant::new(start, 0).unwrap();
        let mut monthly_dates = std::collections::BTreeSet::new();
        for seed in [7, 42] {
            for index in 1..=32 {
                let weekly_or_monthly = if index % 2 == 0 {
                    Monthly
                } else {
                    EveryDays { days: 7 }
                };
                let daily = Daily {
                    checks: 1 + (index % 2) as u8,
                };
                for (style, expected) in [
                    (RetailStyle::Dormant, weekly_or_monthly),
                    (
                        RetailStyle::LongTerm,
                        EveryDays {
                            days: 1 + (index % 5) as u16,
                        },
                    ),
                    (RetailStyle::Noise, daily),
                    (RetailStyle::DipBuyer, daily),
                    (RetailStyle::Momentum, Immediate),
                    (RetailStyle::Panic, Immediate),
                ] {
                    let (cadence, first) = NpcInformationCadence::initial_schedule(
                        &StrategyProfile::Retail(style),
                        seed,
                        AccountId(index),
                        start,
                    )
                    .unwrap();
                    assert_eq!(cadence, expected, "不可重新抽取检查频率");
                    assert_eq!(first.second_of_day(), 0, "首检只分散日期");
                    match expected {
                        Immediate | Daily { .. } | EveryDays { days: 1 } => {
                            assert_eq!(first, midnight)
                        }
                        EveryDays { days } => {
                            assert!((0..i64::from(days)).contains(&first.date().days_since(start)))
                        }
                        Monthly => {
                            assert!(
                                (0..29).contains(&first.date().days_since(start)),
                                "跨闰年二月的首检必须落在首个自然月周期内"
                            );
                            monthly_dates.insert(first);
                        }
                    }
                }
            }
        }
        assert!(monthly_dates.len() > 1, "月度账户不得都在同日检查");
    }

    #[test]
    fn initial_information_schedule_spreads_disclosure_across_closed_days_and_restore() {
        let mut setup = crate::session::npc_working_quote_tests::retail_quote_setup();
        setup.npcs.retail_count = 64;
        setup.start_date = crate::CivilDate::from_ymd(2030, 1, 5).unwrap();
        let mut game = GameSession::new(setup.clone(), 42).unwrap();
        let same = GameSession::new(setup, 42).unwrap();
        let code = StockId(0);
        let first = game.civil_date();
        let second = first.next().unwrap();
        let mut subscribed = Vec::new();
        let mut delayed = Vec::new();
        for (&id, state) in &game.state.npc_attention {
            let replay = &same.state.npc_attention[&id];
            assert_eq!(state.information_cadence, replay.information_cadence);
            assert_eq!(state.next_information_check, replay.next_information_check);
            if state.information_cadence == NpcInformationCadence::Immediate {
                subscribed.push(id);
            } else if state.next_information_check.date() == second {
                delayed.push(id);
            }
            game.state
                .belief_participants
                .get_mut(&id)
                .unwrap()
                .watchlist_mut()
                .record_attention(&code, 0, 0)
                .unwrap();
        }
        assert!(!subscribed.is_empty(), "须覆盖即时订阅者");
        assert!(
            !delayed.is_empty(),
            "须有自然分散至次日的首检，不得全员在开局午夜到期"
        );
        let company = game.state.issuer_of_stock(code).unwrap();
        std::sync::Arc::make_mut(&mut game.state.companies.legacy_mut().unwrap().operations)
            .apply_company_shock(
                &company,
                crate::company::ActiveShock {
                    kind: crate::company::ShockKind::ContractWon,
                    amplitude_bp: 500,
                    starts_on: first,
                    expires_on: second,
                },
            )
            .unwrap();
        let saturday = game.end_civil_day().unwrap();
        let publication = saturday
            .events
            .iter()
            .find_map(|event| match event {
                Event::CompanyDisclosurePublished {
                    publication_id,
                    company: issuer,
                    kind: CompanyDisclosureKind::Announcement,
                    ..
                } if issuer == &company => Some(*publication_id),
                _ => None,
            })
            .expect("周六必须真实发布公告");
        let save = game.save().unwrap();
        let mut resumed = GameSession::restore(&save).unwrap();
        for &id in &subscribed {
            assert_eq!(
                resumed.state.belief_participants[&id]
                    .information()
                    .observed_at_of(publication),
                Some(saturday.disclosure_instant)
            );
        }
        for &id in &delayed {
            assert_eq!(
                resumed.state.npc_attention[&id].next_information_check,
                same.state.npc_attention[&id].next_information_check
            );
            assert_eq!(
                resumed.state.belief_participants[&id]
                    .information()
                    .observed_at_of(publication),
                None
            );
        }
        let sunday = resumed.end_civil_day().unwrap();
        for id in delayed {
            assert_eq!(
                resumed.state.belief_participants[&id]
                    .information()
                    .observed_at_of(publication),
                Some(sunday.disclosure_instant)
            );
        }
        assert_eq!(resumed.tick(), 0, "周末获知消息不应生成行情拍");
    }

    #[test]
    fn information_check_cadence_preserves_personal_natural_month_and_half_day_schedule() {
        let january = crate::CivilDate::from_ymd(2030, 1, 31).unwrap();
        let now = crate::CivilInstant::from_hms(january, 10, 0, 0).unwrap();
        let next = NpcInformationCadence::Monthly.next_after(now).unwrap();
        assert_eq!(next.date().to_iso(), "2030-02-28");
        assert_eq!(next.second_of_day(), now.second_of_day());
        let half_day = NpcInformationCadence::Daily { checks: 2 }
            .next_after(now)
            .unwrap();
        assert_eq!(half_day.date(), january);
        assert_eq!(half_day.second_of_day(), 18 * 3600);
    }

    #[test]
    fn disclosure_delivery_updates_only_relevant_subscriber_without_order_or_price_experience() {
        let mut setup = crate::session::npc_working_quote_tests::two_stock_quote_setup();
        setup.npcs.inst_count = 2;
        let mut session = GameSession::new(setup, 42).unwrap();
        let id = AccountId(1);
        let code = StockId(0);
        session
            .state
            .belief_participants
            .get_mut(&id)
            .unwrap()
            .watchlist_mut()
            .record_attention(&code, 0, 0)
            .unwrap();
        let before = session.save().unwrap();
        let now = session.observation_civil_instant();
        session.deliver_public_information(now).unwrap();
        let participant = &session.state.belief_participants[&id];
        assert!(participant.information().acquired_count() > 0);
        assert!(participant.belief().entry(&code).is_some());
        assert_eq!(participant.price_memory(), &before.price_memories[&id]);
        assert_eq!(session.state.history_reads[&id], before.history_reads[&id]);
        assert_eq!(session.state.next_order_id, before.next_order_id);
        assert_eq!(
            session.state.accounts[&id].cash(),
            before.snapshot.accounts[&id].cash
        );
    }

    #[test]
    fn delayed_information_check_is_personal_and_survives_save_restore() {
        let mut setup = crate::session::npc_working_quote_tests::retail_quote_setup();
        setup.npcs.retail_count = 2;
        let mut session = GameSession::new(setup, 41).unwrap();
        let code = StockId(0);
        let now = session.observation_civil_instant();
        let tomorrow = crate::CivilInstant::new(now.date().next().unwrap(), 18 * 3600).unwrap();
        for id in [AccountId(1), AccountId(2)] {
            session
                .state
                .belief_participants
                .get_mut(&id)
                .unwrap()
                .watchlist_mut()
                .record_attention(&code, 0, 0)
                .unwrap();
            let attention = session.state.npc_attention.get_mut(&id).unwrap();
            attention.information_cadence = NpcInformationCadence::EveryDays { days: 7 };
            attention.next_information_check = tomorrow;
        }
        session
            .state
            .npc_attention
            .get_mut(&AccountId(1))
            .unwrap()
            .information_cadence = NpcInformationCadence::Immediate;
        session.deliver_public_information(now).unwrap();
        assert!(
            session.state.belief_participants[&AccountId(1)]
                .information()
                .acquired_count()
                > 0
        );
        assert_eq!(
            session.state.belief_participants[&AccountId(2)]
                .information()
                .acquired_count(),
            0
        );
        let mut restored = GameSession::restore(&session.save().unwrap()).unwrap();
        assert_eq!(
            restored.state.npc_attention[&AccountId(2)].next_information_check,
            tomorrow
        );
        restored.deliver_public_information(tomorrow).unwrap();
        assert!(
            restored.state.belief_participants[&AccountId(2)]
                .information()
                .acquired_count()
                > 0
        );
        assert!(restored.state.npc_attention[&AccountId(2)].next_information_check > tomorrow);
    }

    #[test]
    fn public_payment_classification_does_not_turn_expense_or_deterioration_into_credit_default() {
        use crate::company::events::PaymentObligationStatus;
        use crate::information::{AnnouncedEvent, AnnouncementRequest};
        let date = crate::CivilDate::from_ymd(2030, 1, 5).unwrap();
        let now = crate::CivilInstant::new(date, 18 * 3600).unwrap();
        let mut library = PublicLibrary::new();
        for (kind, expected) in [
            (crate::company::ShockKind::CreditDeterioration, false),
            (
                crate::company::ShockKind::PaymentFailure {
                    what: "采购未执行".into(),
                    amount: crate::accounting::AccountingAmount::from_cents(10000),
                    obligation_status: PaymentObligationStatus::UncommittedExpense,
                },
                false,
            ),
            (
                crate::company::ShockKind::PaymentFailure {
                    what: "到期本金未付".into(),
                    amount: crate::accounting::AccountingAmount::from_cents(10000),
                    obligation_status: PaymentObligationStatus::ContractualOverdue,
                },
                true,
            ),
        ] {
            let id = library
                .publish_announcement(AnnouncementRequest {
                    company: crate::company::CompanyId(0),
                    occurred_on: date,
                    published_at: now,
                    content: crate::information::AnnouncementContent::Shock(AnnouncedEvent {
                        kind,
                        amplitude_bp: 0,
                        starts_on: date,
                        expires_on: date,
                    }),
                })
                .unwrap();
            assert_eq!(
                credit_default_cause(&library, id, now).unwrap().is_some(),
                expected
            );
            assert!(credit_default_cause(
                &library,
                id,
                crate::CivilInstant::new(date, 17 * 3600).unwrap()
            )
            .is_err());
        }
    }

    #[test]
    fn relevant_correction_is_delivered_as_direct_revaluation_not_ordinary_material() {
        let mut session =
            GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
        let id = AccountId(1);
        let code = StockId(0);
        session
            .state
            .belief_participants
            .get_mut(&id)
            .unwrap()
            .watchlist_mut()
            .record_attention(&code, 0, 0)
            .unwrap();
        let now = session.observation_civil_instant();
        session.deliver_public_information(now).unwrap();
        let prior = session.state.belief_participants[&id]
            .belief()
            .entry(&code)
            .unwrap()
            .used_report_ids[0];
        assert_eq!(
            session
                .state
                .library
                .report(prior, now)
                .unwrap()
                .reports
                .kind,
            crate::accounting::reports::ReportKind::Annual
        );
        assert!(
            session.state.belief_participants[&id]
                .belief()
                .entry(&code)
                .unwrap()
                .used_report_ids
                .len()
                > 1,
            "本case必须先使用较新的中期报告，不能退化成年报到年报"
        );
        let mut saved = session.state.library.save();
        let mut correction = saved
            .reports
            .iter()
            .find(|report| report.id == prior)
            .unwrap()
            .clone();
        let corrected = PublicationId::new(saved.next_seq);
        saved.next_seq += 1;
        correction.id = corrected;
        correction.origin = PublicationOrigin::Correction;
        correction.supersedes = Some(prior);
        correction.reports.version.sequence += 1;
        correction.reports.version.supersedes = Some(correction.reports.version.sequence - 1);
        correction.reports.version.kind = crate::accounting::reports::VersionKind::Correction {
            reason: "本人的公开更正重估测试".into(),
        };
        saved.reports.push(correction);
        session.state.library = std::sync::Arc::new(PublicLibrary::from_parts(saved).unwrap());
        session.deliver_public_information(now).unwrap();
        let entry = session.state.belief_participants[&id]
            .belief()
            .entry(&code)
            .unwrap();
        assert_eq!(
            entry.last_cause.as_ref().unwrap().cause,
            BeliefCause::Correction { report: corrected }
        );
        assert!(entry.used_report_ids.contains(&corrected));
    }

    /// 沿已有 serial_b2 探针模式隔离 OnceLock；父子都受既有进程树 deadline 监督。
    fn run_serial_civil_test_in_child(exact: &str) -> bool {
        if !crate::runtime::step_runtime_enabled() {
            return false;
        }
        let helper = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/run-with-deadline.mjs");
        let output = std::process::Command::new("node")
            .arg(helper)
            .args(["9000", "--"])
            .arg(std::env::current_exe().expect("读取当前 test binary 失败"))
            .args([exact, "--exact", "--test-threads=1"])
            .env("SMG_VERIFY_LEGACY_STEP", "1")
            .output()
            .expect("通过既有 deadline supervisor 启动 serial 子进程失败");
        let stdout = std::str::from_utf8(&output.stdout).expect("serial 子进程 stdout 不是 UTF-8");
        let stderr = std::str::from_utf8(&output.stderr).expect("serial 子进程 stderr 不是 UTF-8");
        let expected_test = format!("test {exact} ... ok");
        let exact_count = stdout.lines().filter(|line| *line == expected_test).count();
        let summaries = stdout
            .lines()
            .filter(|line| line.starts_with("test result:"))
            .collect::<Vec<_>>();
        assert!(
            output.status.success() && exact_count == 1 && summaries.len() == 1
                && summaries[0].starts_with("test result: ok. 1 passed; 0 failed; 0 ignored;"),
            "serial 子进程失败、超时或未执行唯一目标：status={}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status,
        );
        true
    }

    #[test]
    fn successful_nontrading_day_end_delivers_at_real_disclosure_boundary() {
        if run_serial_civil_test_in_child("session::notices::tests::successful_nontrading_day_end_delivers_at_real_disclosure_boundary") {
            return;
        }
        let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
        setup.start_date = crate::CivilDate::from_ymd(2030, 1, 5).unwrap();
        let mut session = GameSession::new(setup, 42).unwrap();
        let id = AccountId(1);
        let code = StockId(0);
        let company = session.state.issuer_of_stock(code).unwrap();
        session
            .state
            .belief_participants
            .get_mut(&id)
            .unwrap()
            .watchlist_mut()
            .record_attention(&code, 0, 0)
            .unwrap();
        let date = session.civil_date();
        std::sync::Arc::make_mut(
            &mut session
                .state
                .companies
                .legacy_mut()
                .expect("此调用仅用于 Legacy 公司状态")
                .operations,
        )
        .apply_company_shock(
            &company,
            crate::company::ActiveShock {
                kind: crate::company::ShockKind::ContractWon,
                amplitude_bp: 500,
                starts_on: date,
                expires_on: date.next().unwrap(),
            },
        )
        .unwrap();
        let cash = session.state.accounts[&id].cash();
        let next_order = session.state.next_order_id;
        assert_eq!(
            session.state.belief_participants[&id]
                .information()
                .acquired_count(),
            0
        );
        let day_end = session.end_civil_day().unwrap();
        let information = session.state.belief_participants[&id].information();
        assert!(information.acquired_count() > 0);
        assert!(information
            .companies()
            .flat_map(|(_, records)| records)
            .all(|record| record.observed_at == day_end.disclosure_instant));
        assert_eq!(session.state.accounts[&id].cash(), cash);
        assert_eq!(session.state.next_order_id, next_order);
        assert!(session.state.history_reads[&id].stocks.is_empty());
        #[cfg(feature = "simulation-diagnostics")]
        assert!(
            session
                .causal_facts()
                .iter()
                .all(|fact| fact.time.stock_clock.is_none()),
            "Closed INFO 不得携证券时钟"
        );
        #[cfg(feature = "simulation-diagnostics")]
        assert!(session.causal_facts().iter().any(|fact| matches!(&fact.kind, crate::diagnostics::causal::CausalFactKind::Acquisition { account, company: acquired_company, published, acquired, .. } if *account == id && *acquired_company == company && *published == day_end.disclosure_instant && *acquired == day_end.disclosure_instant)));
        let saved = session.save().unwrap();
        assert_eq!(
            serde_json::to_value(GameSession::restore(&saved).unwrap().save().unwrap()).unwrap(),
            serde_json::to_value(saved).unwrap()
        );
    }

    #[test]
    fn information_revaluation_failure_rolls_back_entire_day_end() {
        if run_serial_civil_test_in_child(
            "session::notices::tests::information_revaluation_failure_rolls_back_entire_day_end",
        ) {
            return;
        }
        let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
        setup.start_date = crate::CivilDate::from_ymd(2030, 1, 5).unwrap();
        let mut session = GameSession::new(setup, 42).unwrap();
        let id = AccountId(1);
        let code = StockId(0);
        session
            .state
            .belief_participants
            .get_mut(&id)
            .unwrap()
            .watchlist_mut()
            .record_attention(&code, 0, 0)
            .unwrap();
        let mut public = session.state.library.save();
        public
            .reports
            .retain(|report| report.reports.kind != crate::accounting::reports::ReportKind::Annual);
        session.state.library = std::sync::Arc::new(PublicLibrary::from_parts(public).unwrap());
        let before = session.business_state_hash().unwrap();
        let save = serde_json::to_value(session.save().unwrap()).unwrap();
        let error = session.end_civil_day().unwrap_err();
        // 数值断言替代原文本断言 "no own-known annual material"：该 BeliefError 变体
        // （NoOwnAnnualMaterial）由重估路径抛出、经 fault1203（apply_cause 公告重估包装）上抛。
        assert!(
            matches!(&error, SessionError::InvalidSave(fault) if fault.code == 1203),
            "{error}"
        );
        assert_eq!(session.business_state_hash().unwrap(), before);
        assert_eq!(serde_json::to_value(session.save().unwrap()).unwrap(), save);
    }

    #[test]
    fn ignored_old_correction_without_entry_and_foreign_material_are_typed_errors() {
        let session =
            GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
        let id = AccountId(1);
        let code = StockId(0);
        let company = session.state.issuer_of_stock(code).unwrap();
        let now = session.observation_civil_instant();
        let older = session
            .state
            .library
            .reports_for_company(&company, now)
            .into_iter()
            .min_by_key(|report| crate::strategy::own_known_report_priority(report))
            .unwrap()
            .id;
        let mut information = NpcInformationState::new(id);
        for report in session.state.library.reports_for_company(&company, now) {
            information
                .record_acquisition(id, &session.state.library, report.id, now)
                .unwrap();
        }
        let market = session.build_market_view();
        let ctx =
            NpcObservationContext::new(id, &information, &session.state.library, &market).unwrap();
        let spec = session
            .state
            .companies
            .legacy()
            .expect("此调用仅用于 Legacy 公司状态")
            .operations
            .company(&company)
            .unwrap()
            .spec();
        let mut inputs = BeliefInputs {
            ctx: &ctx,
            company,
            kind: spec.kind,
            total_issued_shares: spec.issued_shares,
            as_of_anchor:
                crate::observation::information_clock::InformationTradingAnchor::NoPriorSession,
        };
        let mut belief = session.state.belief_participants[&id].belief().clone();
        assert!(matches!(
            belief.apply_cause(&code, BeliefCause::Correction { report: older }, &inputs),
            Err(crate::strategy::BeliefError::NoBeliefEntry)
        ));
        inputs.company = crate::company::CompanyId(company.0 + 1); // 与发行人互异的外来公司
        assert!(matches!(
            belief.apply_cause(&code, BeliefCause::Correction { report: older }, &inputs),
            Err(crate::strategy::BeliefError::MaterialNotForCompany { .. })
        ));
    }
}
