import type { ReportRoe } from "../types/generated/ReportRoe.ts";
import type { PublicReportPage, PublicReportSummary } from "../types/engine.ts";
import { wireExactKeys, wireRecord, wireTrimmedText } from "./wire-codec.ts";

type Validator = (value: unknown, path: string) => void;
type Shape = Record<string, Validator>;

const record = (value: unknown, path: string) => wireRecord(value, path, TypeError);

function object(shape: Shape): Validator {
  const expectedKeys = Object.keys(shape);
  return (value, path) => {
    const fields = record(value, path);
    wireExactKeys(fields, expectedKeys, path, `${path} 字段不符合公共 DTO 契约`, TypeError);
    for (const [key, validate] of Object.entries(shape)) validate(fields[key], `${path}.${key}`);
  };
}

function array(validate: Validator): Validator {
  return (value, path) => {
    if (!Array.isArray(value)) throw new TypeError(`${path} 必须是数组`);
    value.forEach((entry, index) => validate(entry, `${path}[${index}]`));
  };
}

function optional(validate: Validator): Validator {
  return (value, path) => { if (value !== null) validate(value, path); };
}

function text(value: unknown, path: string): void {
  wireTrimmedText(value, path, TypeError);
}

function choice(choices: readonly string[]): Validator {
  return (value, path) => {
    if (typeof value !== "string" || !choices.includes(value)) throw new TypeError(`${path} 变体无效`);
  };
}

function tagged(variants: Shape): Validator {
  return (value, path) => {
    const fields = record(value, path);
    const keys = Object.keys(fields);
    const tag = keys[0];
    if (keys.length !== 1 || tag === undefined || !Object.hasOwn(variants, tag)) throw new TypeError(`${path} 字段不符合公共 DTO 契约`);
    variants[tag]!(fields[tag], `${path}.${tag}`);
  };
}

function decimalId(value: unknown, path: string): void {
  if (typeof value !== "string" || !/^(0|[1-9]\d*)$/.test(value)) throw new TypeError(`${path} 必须是无损非负十进制字符串`);
}

function amount(value: unknown, path: string): void {
  if (typeof value !== "string" || !/^-?(0|[1-9]\d*)\.\d{2}$/.test(value) || value === "-0.00") throw new TypeError(`${path} 必须是精确十进制字符串`);
}

function date(value: unknown, path: string): void {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(value)) throw new TypeError(`${path} 日期不符合公共 DTO 契约`);
  const parsed = new Date(`${value}T00:00:00Z`);
  if (!Number.isFinite(parsed.getTime()) || parsed.toISOString().slice(0, 10) !== value) throw new TypeError(`${path} 日期不符合公共 DTO 契约`);
}

function secondOfDay(value: unknown, path: string): void {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0 || value > 86_400) throw new TypeError(`${path} 必须是有效日内秒数`);
}

/** wire 的 company_id / scope entity_id 是 u32 数值（ADR 0041 CompanyId/MemberId 数值身份）。 */
function u32Id(value: unknown, path: string): void {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0 || value > 0xFFFF_FFFF) throw new TypeError(`${path} 必须是 u32 数值身份`);
}

function amounts(keys: readonly string[]): Shape {
  return Object.fromEntries(keys.map((key) => [key, amount]));
}

function comparative(available: Validator): Validator {
  return tagged({ Available: available, Unavailable: object({ reason: choice(["NoPriorYearHistory"]) }) });
}

const line = object({ subject: text, amount });
const lines = array(line);

// ── ROE 面（B4a 披露域扩展：PublicReportFinancials.roe）──
// 有符号整数串（i128 投影，ReportRational 分子/分母）。
function integerString(value: unknown, path: string): void {
  if (typeof value !== "string" || !/^-?(0|[1-9]\d*)$/.test(value)) throw new TypeError(`${path} 必须是规范整数十进制字符串`);
}
const roeUnavailableReason = choice([
  "NonPositiveAverageEquity", "MissingNonRecurringIncomeFacts", "IncompleteEquityEventHistory",
  "SameControlCombination", "ComparativePeriodSpecialTreatment", "UnclassifiedEquityEvent",
  "ConsolidatedAttributionFactsUnavailable", "StandaloneHasNoMinorityInterest",
]);
const roeValue = tagged({ Available: object({ numerator: integerString, denominator: integerString }), Unavailable: object({ reason: roeUnavailableReason }) });
const equityEvent = object({ effective_on: date, kind: choice(["Increase", "Decrease", "Other"]), amount });
const equityListing = tagged({ Items: array(equityEvent), Unavailable: object({ reason: roeUnavailableReason }) });
const roe = object({
  basis: (value, path) => { if (value !== "AttributableToOrdinaryShareholders") tagged({ Unsupported: object({ reason: roeUnavailableReason }) })(value, path); },
  ordinary_roe: roeValue,
  adjusted_roe: roeValue,
  weighted_average_parent_equity_cents: roeValue,
  non_recurring: tagged({
    Listed: object({ items: array(object({ code: text, name: text, amount })), parent_net_income_after_deduction: amount }),
    Unavailable: object({ reason: roeUnavailableReason }),
  }),
  equity_events: object({ attributable_to_parent: equityListing, minority_interest: equityListing }),
});
/** 存档 ReportSet 与公共 DTO 共用同一 ROE 结构；先完整校验，再收窄类型。 */
export function assertReportRoe(value: unknown, path: string): asserts value is ReportRoe {
  roe(value, path);
}

const incomeColumns = object({
  operating: lines, investing: lines, financing: lines, discontinued: lines,
  ...amounts(["operating_subtotal", "investing_subtotal", "financing_subtotal", "discontinued_subtotal", "income_tax", "net_income"]),
});
const note = object({
  code: text, name: text, target: tagged({ BalanceSheet: text, Income: text }),
  ...amounts(["opening", "movement", "ytd_movement", "closing"]),
});
const financials = object({
  scope: tagged({ Standalone: object({ entity_id: u32Id }), Consolidated: object({ root_entity_id: u32Id }) }),
  window_start: date, window_end: date,
  version_supersedes: optional(decimalId),
  version_kind: (value, path) => { if (value !== "Original") tagged({ Correction: object({ reason: text }) })(value, path); },
  balance_sheet: object({
    asset_lines: lines, liability_lines: lines, equity_lines: lines,
    ...amounts(["total_assets", "total_liabilities", "total_equity", "equity_to_parent", "liabilities_and_equity", "closing_cash"]),
    prior_year_end: comparative(object({
      lines, ...amounts(["total_assets", "total_liabilities", "total_equity", "equity_to_parent", "liabilities_and_equity"]),
    })),
  }),
  income: object({ quarter: incomeColumns, cumulative: incomeColumns, report_period: incomeColumns, prior_year: comparative(incomeColumns), minority_net_income: optional(amount), net_income_to_parent: optional(amount), report_period_net_income_to_parent: optional(amount) }),
  cash_flow: object({ ...amounts(["operating", "investing", "financing", "net_change", "opening_cash", "closing_cash"]), indirect: lines }),
  equity: object({
    ...amounts(["opening_parent", "net_income", "other_comprehensive", "capital_contributions", "distributions", "closing_parent"]),
    opening_minority: optional(amount), minority_net_income: optional(amount), closing_minority: optional(amount),
  }),
  notes: object({ items: array(note), consolidation_split_items: array(note) }),
  roe,
});
const report = object({
  id: decimalId, company_id: u32Id, source: choice(["SimpleGenerated", "SimulationAccounting"]), period: date, kind: choice(["Monthly", "Quarter", "HalfYear", "Annual"]),
  version_sequence: decimalId, supersedes: optional(decimalId), approved_date: date, approved_second_of_day: secondOfDay,
  published_date: date, published_second_of_day: secondOfDay,
  accounting: object({
    ...amounts(["total_assets", "total_liabilities", "total_equity", "closing_cash", "quarter_net_income", "net_income", "income_tax", "operating_cash_flow", "investing_cash_flow", "financing_cash_flow", "net_cash_change", "report_period_net_income"]),
    prior_year_net_income: comparative(object({ amount })),
  }),
  financials,
});

function validateConsistency(value: PublicReportSummary): void {
  const details = value.financials;
  const balance = details.balance_sheet;
  const income = details.income;
  const cash = details.cash_flow;
  const summaryValues = {
    total_assets: balance.total_assets, total_liabilities: balance.total_liabilities, total_equity: balance.total_equity,
    closing_cash: balance.closing_cash, quarter_net_income: income.quarter.net_income, net_income: income.cumulative.net_income, report_period_net_income: income.report_period.net_income,
    income_tax: income.cumulative.income_tax, operating_cash_flow: cash.operating, investing_cash_flow: cash.investing,
    financing_cash_flow: cash.financing, net_cash_change: cash.net_change,
  };
  for (const key of Object.keys(summaryValues) as (keyof typeof summaryValues)[]) {
    if (value.accounting[key] !== summaryValues[key]) throw new TypeError(`WASM 公开报告.accounting.${key} 与已披露四表不一致`);
  }
  const prior = income.prior_year;
  const summaryPrior = value.accounting.prior_year_net_income;
  if ("Available" in prior ? !("Available" in summaryPrior) || prior.Available.net_income !== summaryPrior.Available.amount : !("Unavailable" in summaryPrior) || prior.Unavailable.reason !== summaryPrior.Unavailable.reason) {
    throw new TypeError("WASM 公开报告.accounting.prior_year_net_income 与已披露比较期不一致");
  }
  const approval = `${value.approved_date} ${value.approved_second_of_day.toString().padStart(5, "0")}`;
  const publication = `${value.published_date} ${value.published_second_of_day.toString().padStart(5, "0")}`;
  if (details.window_start > details.window_end || details.window_end !== value.period || details.window_end >= value.approved_date || approval > publication) {
    throw new TypeError("WASM 公开报告.financials.window 报告期间不一致或批准/发布时序非法");
  }
  if ((details.version_kind === "Original") !== (value.supersedes === null)
    || (details.version_kind === "Original") !== (details.version_supersedes === null)) throw new TypeError("WASM 公开报告.financials.version_kind 更正关系不一致");
  const minority = [income.minority_net_income, income.net_income_to_parent, details.equity.opening_minority, details.equity.minority_net_income, details.equity.closing_minority];
  const consolidated = "Consolidated" in details.scope;
  if (minority.some((amount) => consolidated ? amount === null : amount !== null)
    || (!consolidated && details.notes.consolidation_split_items.length !== 0)) {
    throw new TypeError("WASM 公开报告.financials.scope 与少数股东/合并拆分列不一致");
  }
}

export function parsePublicReport(value: unknown): PublicReportSummary {
  report(value, "WASM 公开报告");
  const parsed = value as PublicReportSummary;
  validateConsistency(parsed);
  return parsed;
}

export function parsePublicReportPage(value: unknown): PublicReportPage {
  object({ reports: array(report), next_cursor: optional(decimalId) })(value, "WASM 公开报告页");
  const parsed = value as PublicReportPage;
  parsed.reports.forEach(validateConsistency);
  return parsed;
}
