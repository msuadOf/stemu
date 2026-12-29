//! 比较流量必须覆盖完整窗口，期末存量独立判断。
use super::fixture::{books_with, entry, yuan};
use engine::accounting::consolidation::MemberId;
use engine::accounting::reports::*;
use engine::accounting::{AccountingPeriod, BusinessKind, CashFlowClass, PostingSide::*};

fn report(as_of: &str, kind: ReportKind, month: u8, sale: bool) -> ReportSet {
    let mut entries = vec![entry(
        1,
        as_of,
        BusinessKind::OpeningBalance,
        CashFlowClass::Financing,
        &[("1002", Debit, 100), ("4001", Credit, 100)],
    )];
    if sale {
        entries.push(entry(
            2,
            "2030-08-03",
            BusinessKind::CashRevenue,
            CashFlowClass::Operating,
            &[("1002", Debit, 7), ("6001", Credit, 7)],
        ));
    }
    let books = books_with(
        engine::company::industrial::industrial_account_chart(),
        entries,
    );
    generate_report_set(ReportRequest {
        period: AccountingPeriod::from_ymd(2031, month).unwrap(),
        kind,
        source: ReportSource::Standalone {
            id: MemberId(0),
            books: &books,
            industry: IndustryPresentation::Industrial,
        },
        version: ReportVersion {
            sequence: 1,
            supersedes: None,
            kind: VersionKind::Original,
        },
        adjustments: &super::fixture::NO_ADJUSTMENTS,
    })
    .unwrap()
}

#[test]
fn opening_is_a_balance_only() {
    let r = report("2030-12-31", ReportKind::Annual, 12, false);
    assert!(matches!(
        r.balance_sheet.prior_year_end,
        Comparative::Available(_)
    ));
    assert_eq!(
        r.income.prior_year,
        Comparative::Unavailable {
            reason: UnavailableReason::NoPriorYearHistory
        }
    );
}

#[test]
fn partial_year_can_contain_a_complete_quarter() {
    for (kind, month) in [
        (ReportKind::Annual, 12),
        (ReportKind::HalfYear, 6),
        (ReportKind::Monthly, 6),
    ] {
        assert!(matches!(
            report("2030-06-30", kind, month, true).income.prior_year,
            Comparative::Unavailable { .. }
        ));
    }
    for kind in [ReportKind::Quarter, ReportKind::Monthly] {
        let month = if kind == ReportKind::Quarter { 9 } else { 8 };
        let Comparative::Available(prior) =
            report("2030-06-30", kind, month, true).income.prior_year
        else {
            panic!("应有完整同期")
        };
        assert_eq!(
            prior.line_amount(IncomeLine::OperatingRevenue),
            Some(yuan(7))
        );
    }
}

#[test]
fn complete_dormant_year_has_an_explicit_zero() {
    let Comparative::Available(prior) = report("2029-12-31", ReportKind::Annual, 12, false)
        .income
        .prior_year
    else {
        panic!("完整静止年度")
    };
    assert_eq!(
        prior.line_amount(IncomeLine::OperatingRevenue),
        Some(yuan(0))
    );
}
