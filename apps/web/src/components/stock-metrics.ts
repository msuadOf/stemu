import type { PublicReportSummary } from "../types/engine.ts";

export function formatTurnoverRate(volume: number | undefined, shares: number | undefined, missing = "--"): string {
  if (volume === undefined || !shares) return missing;
  const percent = volume / shares * 100;
  if (percent > 0 && percent < 0.01) return "<0.01%";
  return `${percent.toFixed(2)}%`;
}

/** 从已披露财报中提取用于静态/TTM 市盈率的年度净利润（元字符串），无有效财报返回 null。 */
export function latestAnnualNetIncomeYuan(reports: readonly PublicReportSummary[] | undefined): string | null {
  if (!reports || reports.length === 0) return null;
  const annual = reports.find((report) => report.kind === "Annual");
  if (annual !== undefined) return annual.accounting.net_income;
  const quarterly = reports.filter((report) => report.kind === "Quarter").slice(0, 4);
  if (quarterly.length === 4) {
    let sum = 0;
    for (const report of quarterly) {
      const value = Number(report.accounting.quarter_net_income);
      if (!Number.isFinite(value)) return null;
      sum += value;
    }
    return sum.toFixed(2);
  }
  return null;
}

export function computePeRatio(
  totalShares: string | undefined,
  priceCents: string,
  annualNetIncomeYuan: string | null | undefined,
): string {
  if (totalShares === undefined || !annualNetIncomeYuan) return "--";
  const netIncome = Number(annualNetIncomeYuan);
  if (!Number.isFinite(netIncome)) return "--";
  if (netIncome <= 0) return "亏损";
  const marketCapYuan = Number(BigInt(priceCents) * BigInt(totalShares)) / 100;
  const pe = marketCapYuan / netIncome;
  return Number.isFinite(pe) && pe > 0 ? pe.toFixed(2) : "--";
}
