/**
 * 拆单任务（会话内 Web 功能，不是交易所原生委托类型，也不写入存档）。
 *
 * 玩家给出总量、每笔数量与游戏时间间隔，任务按游戏进度逐笔提交普通限价/市价委托。
 * 进度只统计“已提交并被宿主接收的申报数量”，不是成交数量；每笔仍由 engine 做整手、可卖、T+1、
 * 板块单笔上限和资金校验，最终以 engine 受理与撮合为准。
 */
import type { TradeDraft, TradeSide } from "./quick-trading.ts";

export type SplitJobStatus = "running" | "paused" | "completed" | "stopped";

export interface SplitPlan {
  readonly code: string;
  readonly side: TradeSide;
  /** 总量（手，整数）。 */
  readonly totalLots: number;
  /** 每笔数量（手，整数）。最后一笔取剩余量。 */
  readonly sliceLots: number;
  /** 两笔之间的游戏秒间隔（压缩休市后的游戏秒）。 */
  readonly intervalSeconds: number;
  /** 上一笔仍有活动挂单或尚未得到引擎回执时暂缓下一笔。 */
  readonly waitForWorking: boolean;
  /** 创建时冻结的价格方式；后续修改委托票面不影响已创建的任务。 */
  readonly pricing: Pick<TradeDraft, "priceMode" | "priceText" | "orderKind">;
}

export interface SplitJob {
  readonly id: number;
  readonly plan: SplitPlan;
  submittedLots: number;
  submissions: number;
  status: SplitJobStatus;
  nextSecond: number;
  /** 已提交、尚未观察到同股票本人引擎回执（受理 / 成交 / 撤单 / 拒绝）。 */
  awaitingOutcome: boolean;
  message: string;
}

export const SPLIT_INTERVAL_OPTIONS = [1, 2, 3, 5, 10, 15, 30, 60, 120, 300] as const;

export interface SplitPlanInput {
  readonly totalText: string;
  readonly sliceText: string;
  readonly intervalSeconds: number;
}

export type SplitPlanCheck =
  | { readonly ok: true; readonly totalLots: number; readonly sliceLots: number; readonly intervalSeconds: number }
  | { readonly ok: false; readonly field: "total" | "slice" | "interval"; readonly message: string };

function wholeLots(text: string): number | null {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const value = Number(trimmed);
  return Number.isSafeInteger(value) ? value : null;
}

/** 校验拆单表单；拆单只接受整数手，零股请用普通委托一次卖出。 */
export function checkSplitPlan(input: SplitPlanInput): SplitPlanCheck {
  const totalLots = wholeLots(input.totalText);
  if (totalLots === null || totalLots < 1) return { ok: false, field: "total", message: "拆单总量须为正整数手；零股请用普通委托一次卖出" };
  const sliceLots = wholeLots(input.sliceText);
  if (sliceLots === null || sliceLots < 1) return { ok: false, field: "slice", message: "每笔数量须为正整数手" };
  if (sliceLots > totalLots) return { ok: false, field: "slice", message: "每笔数量不能大于总量" };
  if (!Number.isFinite(input.intervalSeconds) || input.intervalSeconds < 1) return { ok: false, field: "interval", message: "拆单间隔至少 1 游戏秒" };
  return { ok: true, totalLots, sliceLots, intervalSeconds: input.intervalSeconds };
}

export function remainingLots(job: Pick<SplitJob, "plan" | "submittedLots">): number {
  return Math.max(0, job.plan.totalLots - job.submittedLots);
}

export function nextSliceLots(job: Pick<SplitJob, "plan" | "submittedLots">): number {
  return Math.min(job.plan.sliceLots, remainingLots(job));
}

export type SplitDecision =
  | { readonly kind: "submit"; readonly lots: number }
  | { readonly kind: "idle" }
  | { readonly kind: "wait-time" }
  | { readonly kind: "wait-outcome" }
  | { readonly kind: "wait-working"; readonly count: number }
  | { readonly kind: "wait-sync" };

export interface SplitTickContext {
  readonly nowSecond: number;
  /** 本人同股票同方向的活动挂单数；null 表示活动委托尚未与快照同步。 */
  readonly workingCount: number | null;
  readonly busy: boolean;
}

/** 决定拆单任务在当前游戏进度下的下一步；不修改任务状态。 */
export function decideSplit(job: SplitJob, context: SplitTickContext): SplitDecision {
  if (job.status !== "running" || remainingLots(job) === 0) return { kind: "idle" };
  if (context.busy || context.nowSecond < job.nextSecond) return { kind: "wait-time" };
  if (job.plan.waitForWorking) {
    if (job.awaitingOutcome) return { kind: "wait-outcome" };
    if (context.workingCount === null) return { kind: "wait-sync" };
    if (context.workingCount > 0) return { kind: "wait-working", count: context.workingCount };
  }
  return { kind: "submit", lots: nextSliceLots(job) };
}

export const SPLIT_WAIT_MESSAGES: Record<Exclude<SplitDecision["kind"], "submit" | "idle" | "wait-time">, string> = {
  "wait-outcome": "等待上一笔的引擎回执",
  "wait-working": "上一笔仍有活动挂单，暂缓下一笔",
  "wait-sync": "等待活动委托与行情同步",
};

/** 本人事件中可作为“上一笔已有回执”的事实；按股票匹配，同股票的手动委托回执也会解除等待。 */
export interface SplitOutcomeFact {
  readonly kind: "accepted" | "rejected" | "canceled" | "traded";
  readonly code: string;
  readonly side?: TradeSide;
}

export function outcomeMatches(job: SplitJob, fact: SplitOutcomeFact): boolean {
  if (fact.code !== job.plan.code) return false;
  return fact.side === undefined || fact.side === job.plan.side;
}

export const SPLIT_STATUS_LABELS: Record<SplitJobStatus, string> = {
  running: "执行中",
  paused: "已暂停",
  completed: "已全部提交",
  stopped: "已停止",
};

const PRICE_MODE_LABELS: Record<TradeDraft["priceMode"], string> = { fixed: "指定价", bid: "买一价（每笔提交时取当前）", ask: "卖一价（每笔提交时取当前）", lowest: "最小（Lowest，按受理时规则确定）", highest: "最大（Highest，按受理时规则确定）" };

/** 拆单价格方式的中文描述。 */
export function pricingText(pricing: Pick<TradeDraft, "priceMode" | "priceText" | "orderKind">): string {
  if (pricing.orderKind === "market") return "市价委托";
  return pricing.priceMode === "fixed" ? `限价 ${pricing.priceText} 元` : `限价 · ${PRICE_MODE_LABELS[pricing.priceMode]}`;
}
