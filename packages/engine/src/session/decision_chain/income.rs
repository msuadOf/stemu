//! 个人从最近一次已知派现推测未来分红意愿。信号只参与分析，不代表股息到账或取得登记资格。
use crate::calendar::CivilInstant;
use crate::company::CompanyId;
use crate::information::{AnnouncementContent, NpcObservationContext};
use crate::plans::{
    blend_candidate, CandidateAssessment, CandidateSignals, SignalContribution, SignalScore,
};
use crate::strategy::AnalysisWeights;
use crate::strategy::BeliefBook;
use crate::Money;

pub(super) fn personal_income<M>(
    ctx: &NpcObservationContext<'_, M>,
    company: CompanyId,
    now: CivilInstant,
    belief: &BeliefBook,
    price: Money,
    signals: &mut CandidateSignals,
    effective_weights: &AnalysisWeights,
) {
    let weights = belief.analysis().weights();
    if weights.fundamental_bp() == 0 {
        return;
    }
    // 游戏假设：重基本面且不依赖追涨的账户，更看重未来现金回报。
    let preference = weights.fundamental_bp() * (10_000 - weights.trend_bp()) / 10_000;
    if let Some(gross) = last_dividend(ctx, company, now) {
        apply_income(
            signals,
            effective_weights,
            price,
            gross,
            preference,
            belief.assumptions().equity_cost_bp,
        );
    }
}

fn apply_income(
    signals: &mut CandidateSignals,
    weights: &AnalysisWeights,
    price: Money,
    gross: Money,
    preference: u32,
    equity_cost_bp: i32,
) {
    // 缺少估值时，新增权重会改变混合分母。仅在分红意愿能改善现有综合判断时
    // 启用该分项，否则保留原有的缺失原因、可用权重和信号归因。
    let prior = match signals.fundamental.score() {
        Some(score) => SignalContribution::available(score),
        None => match blend_candidate(weights, signals) {
            CandidateAssessment::Scored { score, .. } => SignalContribution::available(score),
            CandidateAssessment::InsufficientInformation { .. } => signals.fundamental.clone(),
        },
    };
    let updated = blend_income(price, gross, preference, equity_cost_bp, prior.clone());
    if updated != prior {
        signals.fundamental = updated;
    }
}

fn last_dividend<M>(
    ctx: &NpcObservationContext<'_, M>,
    company: CompanyId,
    now: CivilInstant,
) -> Option<Money> {
    // 只取一年内最新方案，不把多期金额相加或年化。已知股本单位可能改变时，
    // 停用此前的每股数，直到获得新的现金分红方案。
    let latest = ctx
        .known_company_announcements(company, now)
        .into_iter()
        .filter(|item| now.date().days_since(item.published_at.date()) < 365)
        .filter(|item| {
            !matches!(
                item.content,
                AnnouncementContent::Shock(_) | AnnouncementContent::IssuerRepurchase(_)
            )
        })
        .max_by_key(|item| (item.published_at, item.id))?;
    match &latest.content {
        AnnouncementContent::CashDividend(cash) => Some(cash.plan.gross_per_share),
        _ => None,
    }
}

fn blend_income(
    price: Money,
    gross: Money,
    preference: u32,
    equity_cost_bp: i32,
    base: SignalContribution,
) -> SignalContribution {
    assert!(
        price.cents() > 0 && preference <= 10_000,
        "分红分析要求正价和有效个人权重"
    );
    // 假设个人要求股息覆盖权益资本成本的三分之一，超出门槛 4 个百分点时意愿饱和。
    // 低派现不构成卖出理由，也不能凭空抵消估值分歧。
    let threshold = equity_cost_bp / 3;
    let yield_bp = i128::from(gross.cents()) * 10_000 / i128::from(price.cents());
    let strength = ((yield_bp - i128::from(threshold)) * 25).clamp(0, 10_000) as i64;
    if strength == 0 || preference == 0 {
        return base;
    }
    let prior = base.score().map_or(0, |score| i64::from(score.value()));
    if strength <= prior {
        return base;
    }
    let score = prior + (strength - prior) * i64::from(preference) * strength / 100_000_000;
    if score == prior {
        return base;
    }
    SignalContribution::available(
        SignalScore::new(score as i32).expect("加权结果必在两个有效分数之间"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{CivilDate, CivilInstant};
    use crate::company::CompanyId;
    use crate::information::{
        AnnouncementContent, AnnouncementRequest, CashDividendAnnouncement, NpcInformationState,
        NpcObservationContext, PublicLibrary,
    };
    use crate::orderbook::AccountId;
    use crate::Money;

    #[test]
    fn dividend_evidence_requires_personal_read_and_survives_compaction() {
        let announced_on = CivilDate::from_iso("2030-04-20").unwrap();
        let plan = crate::company::cash_dividend::CashDividendPlan {
            plan_id: "dividend-1".into(),
            issuer: CompanyId(0),
            stock: crate::account::StockCode("600001".into()),
            exchange: crate::calendar::CalendarExchange::Sse,
            formula: crate::company::ex_reference_price::CashDividendFormula::StandardCashOnly,
            approved_on: CivilDate::from_iso("2030-04-01").unwrap(),
            announced_on,
            registered_on: announced_on.next().unwrap(),
            ex_dividend_on: CivilDate::from_iso("2030-04-22").unwrap(),
            payable_on: CivilDate::from_iso("2030-04-23").unwrap(),
            gross_per_share: Money::from_cents(80),
            distributable_amount: Money::from_cents(1000),
        };
        let published_at = CivilInstant::from_hms(announced_on, 18, 0, 0).unwrap();
        let mut library = PublicLibrary::new();
        let mut prior = plan.clone();
        prior.plan_id = "prior".into();
        prior.approved_on = CivilDate::from_iso("2029-04-01").unwrap();
        prior.announced_on = CivilDate::from_iso("2029-04-20").unwrap();
        prior.registered_on = prior.announced_on.next().unwrap();
        prior.ex_dividend_on = CivilDate::from_iso("2029-04-22").unwrap();
        prior.payable_on = CivilDate::from_iso("2029-04-23").unwrap();
        prior.gross_per_share = Money::from_cents(20);
        let id = library
            .publish_announcement(AnnouncementRequest {
                company: CompanyId(0),
                occurred_on: announced_on,
                published_at,
                content: AnnouncementContent::CashDividend(CashDividendAnnouncement {
                    plan,
                    total_gross: Money::from_cents(800),
                }),
            })
            .unwrap();
        let prior_id = library.publish_announcement(AnnouncementRequest {
            company: CompanyId(0),
            occurred_on: prior.announced_on,
            published_at: CivilInstant::from_hms(prior.announced_on, 18, 0, 0).unwrap(),
            content: AnnouncementContent::CashDividend(CashDividendAnnouncement {
                plan: prior, total_gross: Money::from_cents(200),
            }),
        }).unwrap();
        let owner = AccountId(1);
        let mut state = NpcInformationState::new(owner);
        let observed = CivilInstant::from_hms(announced_on.next().unwrap(), 9, 0, 0).unwrap();
        let read = |s: &NpcInformationState, now, company| {
            let ctx = NpcObservationContext::new(owner, s, &library, &()).unwrap();
            last_dividend(&ctx, company, now)
        };
        assert_eq!(read(&state, observed, CompanyId(0)), None);
        state
            .record_acquisition(owner, &library, id, observed)
            .unwrap();
        assert_eq!(read(&state, published_at, CompanyId(0)), None);
        assert_eq!(read(&state, observed, CompanyId(1)), None);
        assert_eq!(
            read(&state, observed, CompanyId(0)),
            Some(Money::from_cents(80))
        );
        let mut informed = state.clone();
        informed.record_acquisition(owner, &library, prior_id, observed).unwrap();
        assert!(informed.compact_acquired_announcements(&library.all_company_announcement_ids()));
        assert_eq!(read(&informed, observed, CompanyId(0)), Some(Money::from_cents(50)));
        assert!(state.compact_acquired_announcements(&library.all_company_announcement_ids()));
        assert_eq!(
            read(&state, observed, CompanyId(0)),
            Some(Money::from_cents(80))
        );
        use crate::strategy::{
            AnalysisProfile, AnalysisWeights, FundamentalMethod, InstitutionStyle, RetailStyle,
            StrategyProfile,
        };
        let analysis = AnalysisProfile::new(
            AnalysisWeights::new(8000, 1000, 1000, 0, 0).unwrap(),
            Some(FundamentalMethod::EarningsMultiple),
        )
        .unwrap();
        let ctx = NpcObservationContext::new(owner, &state, &library, &()).unwrap();
        for profile in [
            StrategyProfile::Retail(RetailStyle::LongTerm),
            StrategyProfile::Institution(InstitutionStyle::Defensive),
        ] {
            let belief = BeliefBook::new(
                owner,
                profile,
                analysis.clone(),
                &mut crate::session::SplitMix64::new(42),
            );
            let base = SignalContribution::available(SignalScore::new(-5000).unwrap());
            let score = |price| {
                let mut signals = CandidateSignals {
                    fundamental: base.clone(),
                    trend: base.clone(),
                    technical: base.clone(),
                    price_volume: base.clone(),
                    experience: base.clone(),
                };
                personal_income(
                    &ctx,
                    CompanyId(0),
                    observed,
                    &belief,
                    Money::from_cents(price),
                    &mut signals,
                    &analysis.weights(),
                );
                signals.fundamental
            };
            assert!(score(800).score().unwrap().value() > 0);
            assert_eq!(score(4000), base);
        }
        let stale =
            CivilInstant::from_hms(CivilDate::from_iso("2031-04-21").unwrap(), 9, 0, 0).unwrap();
        assert_eq!(read(&state, stale, CompanyId(0)), None);
    }

    #[test]
    fn annual_evidence_is_visible_only_after_personal_acquisition() {
        let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
        setup.start_date = CivilDate::from_iso("2030-09-02").unwrap();
        let session = crate::session::GameSession::new(setup, 42).unwrap();
        let now = session.chain_observation_instant();
        let library = &session.state.library;
        let company = CompanyId(0);
        let report = library.reports_for_company(&company, now).into_iter()
            .find(|r| r.reports.kind == crate::accounting::reports::ReportKind::Annual).unwrap();
        let owner = AccountId(1);
        let mut state = NpcInformationState::new(owner);
        let read = |state: &NpcInformationState, at| {
            let ctx = NpcObservationContext::new(owner, state, library, &()).unwrap();
            annual_support(&ctx, company, at)
        };
        assert!(read(&state, now).is_empty());
        state.record_acquisition(owner, library, report.id, now).unwrap();
        assert!(read(&state, report.published_at).is_empty());
        let facts = crate::strategy::extract_annual_facts(report, &company, now).unwrap();
        let cash = matches!(facts.scope, crate::accounting::consolidation::ScopeId::Standalone(_))
            .then_some(facts.operating_cf.cents());
        assert_eq!(read(&state, now), vec![(facts.net_income_to_parent.cents(),cash)]);
    }

    #[test]
    fn income_can_outweigh_expensive_valuation_but_not_create_a_dividend() {
        use crate::plans::{SignalContribution, SignalScore, SignalUnavailableReason};
        let expensive = SignalContribution::available(SignalScore::new(-5000).unwrap());
        let price = Money::from_cents(1000);
        let mix =
            |gross, weight, base| blend_income(price, Money::from_cents(gross), weight, 1200, base);
        assert_eq!(mix(20, 8000, expensive.clone()), expensive);
        assert_eq!(mix(40, 8000, expensive.clone()), expensive);
        let high_hurdle = blend_income(price, Money::from_cents(50), 8000, 1600, expensive.clone());
        assert_eq!(high_hurdle, expensive);
        assert!(mix(50, 8000, expensive.clone()).score().unwrap().value() > -5000);
        assert_eq!(mix(80, 0, expensive.clone()), expensive);
        assert!(mix(80, 8000, expensive.clone()).score().unwrap().value() > 0);
        assert!(mix(80, 1000, expensive).score().unwrap().value() < 0);
        let unavailable =
            SignalContribution::unavailable(SignalUnavailableReason::FundamentalUnavailable);
        assert!(mix(80, 8000, unavailable).score().unwrap().value() > 0);
    }
}

#[cfg(test)]
#[test]
fn dividend_never_dilutes_a_stronger_trend_without_a_valuation() {
    use crate::plans::{blend_candidate, CandidateSignals, SignalUnavailableReason};
    let weights = crate::strategy::AnalysisWeights::new(8000, 2000, 0, 0, 0).unwrap();
    let unavailable =
        SignalContribution::unavailable(SignalUnavailableReason::FundamentalUnavailable);
    let mut signals = CandidateSignals {
        fundamental: unavailable.clone(),
        trend: SignalContribution::available(SignalScore::new(10_000).unwrap()),
        technical: unavailable.clone(),
        price_volume: unavailable.clone(),
        experience: unavailable,
    };
    let before = blend_candidate(&weights, &signals);
    apply_income(
        &mut signals,
        &weights,
        Money::from_cents(1000),
        Money::from_cents(50),
        6400,
        1200,
    );
    assert_eq!(blend_candidate(&weights, &signals), before);
}
