import type { GameConfig, Intent, MarketSnap, SessionSetup, Snapshot } from "../types/engine.ts";
import { aSharePriceLimits, MAX_INTENT_SHARES, parseShareQuantity, parseYuanPrice, validateAShareQuantity } from "../utils/trade-input.ts";
import { moneyToBigInt, moneyFromBigInt, centsToYuanText, yuanTextToCents } from "../utils/money.ts";
import { checkSplitPlan, decideSplit, outcomeMatches, SPLIT_STATUS_LABELS, SPLIT_WAIT_MESSAGES, type SplitJob, type SplitOutcomeFact, type SplitPlanInput } from "./split-order.ts";

export type TradeSide = "Buy" | "Sell";
export type PriceMode = "fixed" | "bid" | "ask" | "lowest" | "highest";
export type BookField = "price" | "quantity";
export interface TradeDraft { priceText: string; quantityText: string; priceMode: PriceMode; orderKind: "limit" | "market"; interval: number; multiplier?: number }
export interface RepeatingTrade { code: string; side: TradeSide; enabled: boolean; status: string; nextSecond: number }
/** 拆单任务观察的本人事实与活动挂单；workingOrders 为 null 表示活动委托尚未与快照同步。 */
export interface SplitObservation { readonly facts?: readonly SplitOutcomeFact[]; readonly workingOrders?: readonly { readonly code: string; readonly side: TradeSide }[] | null }
interface Options { setup(): SessionSetup; snapshot(): Snapshot | null; autoAllowed(): boolean; submit(intent: Intent): Promise<void> }

export function fractionLots(lots: bigint, divisor: number): bigint {
  if (!Number.isSafeInteger(divisor) || divisor < 1 || lots < 0n) throw new Error("数量比例必须使用非负手数和正整数除数");
  return lots / BigInt(divisor);
}
function roundEven(value: bigint, shift: number): bigint {
  if (shift <= 0) return value << BigInt(-shift);
  const divisor = 1n << BigInt(shift), quotient = value / divisor, remainder = value % divisor;
  return quotient + (remainder * 2n > divisor || (remainder * 2n === divisor && quotient % 2n !== 0n) ? 1n : 0n);
}
function binaryFloat(value: bigint, exponent: number): [bigint, number] {
  const shift = Math.max(0, value.toString(2).length - 53);
  return [roundEven(value, shift), exponent + shift];
}
/** 与 engine Money::apply_rate 的 binary64 乘法及银行家舍入一致，金额始终用 BigInt。 */
export function applyFeeRate(gross: bigint, rate: number): bigint {
  if (gross < 0n || !Number.isFinite(rate) || rate < 0) throw new Error("费用计算必须使用非负金额与有限非负费率");
  if (rate === 0 || gross === 0n) return 0n;
  if (rate === 1) return gross;
  const buffer = new ArrayBuffer(8), view = new DataView(buffer);
  view.setFloat64(0, rate); const bits = view.getBigUint64(0);
  const encodedExponent = Number((bits >> 52n) & 2047n);
  const significand = (bits & ((1n << 52n) - 1n)) + (encodedExponent === 0 ? 0n : 1n << 52n);
  const [integer, integerExponent] = binaryFloat(gross, 0);
  const [product, exponent] = binaryFloat(integer * significand, integerExponent + (encodedExponent === 0 ? -1074 : encodedExponent - 1075));
  return roundEven(product, -exponent);
}
export function buyReservation(gross: bigint, config: GameConfig): bigint {
  const commission = applyFeeRate(gross, config.commission_rate), minimum = moneyToBigInt(config.commission_min);
  return gross + (commission > minimum ? commission : minimum) + applyFeeRate(gross, 0.00001);
}
export function buyingCapacity(cash: string, price: string, config: GameConfig): bigint {
  const available = moneyToBigInt(cash), limit = moneyToBigInt(price);
  if (available < 0n || limit <= 0n) throw new Error("可买计算缺少合法可用资金或价格");
  let low = 0n, high = available / limit / 100n;
  while (low < high) { const middle = (low + high + 1n) / 2n; if (buyReservation(middle * 100n * limit, config) <= available) low = middle; else high = middle - 1n; }
  return low;
}
export function pickBookDraft(market: MarketSnap, side: TradeSide, index: number, field: BookField, quantityText: string, capacity: bigint) {
  const levels = side === "Buy" ? market.asks : market.bids;
  const level = levels[index]; if (!level || index < 0 || index >= 5) throw new Error("该盘口档位没有真实挂单");
  const accumulated = levels.slice(0, index + 1).reduce((total, item) => total + BigInt(item[1]), 0n) / 100n;
  return { priceText: centsToYuanText(level[0]), quantityText: field === "price" ? quantityText : String(accumulated < capacity ? accumulated : capacity) };
}
/** 压缩休市后的游戏秒进度；与 TradingTimeline 相同的阶段比例，保留亚秒间隔精度。 */
export function tradingSecond(tick: number, setup: SessionSetup, dayStartTick?: number, dayOverride?: number): number {
  const day = dayOverride !== undefined ? dayOverride : Math.floor(tick / setup.ticks_per_day);
  const offset = dayStartTick !== undefined ? Math.max(0, tick - dayStartTick) : tick % setup.ticks_per_day;
  const opening = setup.auction_ticks, closing = setup.closing_auction_ticks, continuous = setup.ticks_per_day - opening - closing;
  const openingSeconds = opening > 0 ? 900 : 0, closingSeconds = closing > 0 ? 180 : 0;
  const continuousSeconds = closing > 0 ? 14220 : 14400;
  const base = day * (openingSeconds + continuousSeconds + closingSeconds);
  if (opening > 0 && offset < opening) return base + offset * openingSeconds / opening;
  if (closing > 0 && offset >= setup.ticks_per_day - closing) return base + openingSeconds + continuousSeconds + (offset - setup.ticks_per_day + closing) * closingSeconds / closing;
  return base + openingSeconds + (offset - opening) * continuousSeconds / continuous;
}
export class QuickTrading {
  private readonly drafts = new Map<string, TradeDraft>();
  private readonly repeating = new Map<string, RepeatingTrade>();
  private readonly pending = new Set<string>();
  private readonly listeners = new Set<() => void>();
  private revision = 0;
  private epoch = 0;
  private timelineVersion = 0;
  private lastTick = -1;
  private readonly reservations: { timelineVersion: number; tick: number; seq: string; code: string; side: TradeSide; qty: number; cash: bigint }[] = [];
  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  readonly version = () => this.revision;
  private readonly options: Options;
  private readonly statuses = new Map<string, string>();
  private readonly splits = new Map<number, SplitJob>();
  private splitSequence = 0;
  constructor(options: Options) { this.options = options; }
  status(code: string, side: TradeSide) { return this.statuses.get(this.key(code, side)) ?? ""; }
  private changed() { this.revision += 1; this.listeners.forEach(listener => listener()); }
  private key(code: string, side: TradeSide) { return `${code}:${side}`; }
  private snapshot(): Snapshot { const snapshot = this.options.snapshot(); if (!snapshot) throw new Error("游戏行情尚未就绪"); return snapshot; }
  draft(code: string, side: TradeSide): TradeDraft {
    const key = this.key(code, side); let draft = this.drafts.get(key);
    if (!draft) { const market = this.options.snapshot()?.markets[code]; draft = { priceText: market ? centsToYuanText(market.last_price) : "", quantityText: "1", priceMode: "fixed", orderKind: "limit", interval: 1 }; this.drafts.set(key, draft); }
    return draft;
  }
  edit(code: string, side: TradeSide, patch: Partial<TradeDraft>) { this.drafts.set(this.key(code, side), { ...this.draft(code, side), ...patch }); this.changed(); }
  price(code: string, side: TradeSide, draft: TradeDraft = this.draft(code, side)): string {
    const market = this.snapshot().markets[code];
    if (!market) throw new Error(`缺少 ${code} 的真实行情`);
    if (draft.orderKind === "market" || draft.priceMode === "highest" || draft.priceMode === "lowest") {
      const spec = this.options.setup().stocks.find(stock => stock.code === code); if (!spec) throw new Error(`缺少 ${code} 的交易规则`);
      const limits = aSharePriceLimits(market.last_close, spec.category);
      return draft.priceMode === "lowest" && draft.orderKind !== "market" ? limits.down : limits.up;
    }
    if (draft.priceMode === "bid" || draft.priceMode === "ask") { const price = draft.priceMode === "bid" ? market.best_bid : market.best_ask; if (price === null) throw new Error(draft.priceMode === "bid" ? "买一暂无报价" : "卖一暂无报价"); return price; }
    return parseYuanPrice(draft.priceText);
  }
  capacity(code: string, side: TradeSide, draft: TradeDraft = this.draft(code, side)): bigint {
    const snapshot = this.snapshot(), account = snapshot.accounts[0]; if (!account) throw new Error("缺少当前玩家账户");
    const spec = this.options.setup().stocks.find(stock => stock.code === code);
    if (!spec) throw new Error(`缺少 ${code} 的交易规则`);
    const maxLots = BigInt(MAX_INTENT_SHARES) / 100n;
    if (side === "Sell") {
      const position = account.positions[code], pending = this.reservations.filter(item => item.code === code && item.side === "Sell").reduce((sum, item) => sum + item.qty, 0);
      const sellableLots = BigInt(Math.max(0, (position ? position.qty - position.t1_locked : 0) - (account.reserved_sell_qty[code] ?? 0) - pending)) / 100n;
      return sellableLots < maxLots ? sellableLots : maxLots;
    }
    const affordableLots = buyingCapacity(this.availableCash(), this.price(code, side, draft), this.options.setup().config);
    return affordableLots < maxLots ? affordableLots : maxLots;
  }
  availableCash(): string {
    const account = this.snapshot().accounts[0];
    if (!account) throw new Error("缺少当前玩家账户");
    const pending = this.reservations.reduce((sum, item) => sum + item.cash, 0n);
    const cash = moneyToBigInt(account.cash) - moneyToBigInt(account.reserved_cash) - pending;
    return moneyFromBigInt(cash > 0n ? cash : 0n);
  }
  pendingReservations(side?: TradeSide): { count: number; cash: string; qty: number } {
    let count = 0;
    let cash = 0n;
    let qty = 0;
    for (const item of this.reservations) {
      if (side !== undefined && item.side !== side) continue;
      count += 1;
      cash += item.cash;
      qty += item.qty;
    }
    return { count, cash: moneyFromBigInt(cash), qty };
  }
  /** 手动释放已完成提交、等待下一拍引擎受理的本地预占（不触碰正在传输中的 in-flight 请求；引擎权威账务仍严格校检资金）。 */
  clearPendingReservations(side?: TradeSide): number {
    let removed = 0;
    for (let index = this.reservations.length - 1; index >= 0; index--) {
      const item = this.reservations[index]!;
      if (side !== undefined && item.side !== side) continue;
      if (!this.pending.has(this.key(item.code, item.side))) {
        this.reservations.splice(index, 1);
        removed += 1;
      }
    }
    if (removed > 0) this.changed();
    return removed;
  }
  pick(code: string, side: TradeSide, index: number, field: BookField) {
    const market = this.snapshot().markets[code]; if (!market) throw new Error(`缺少 ${code} 的盘口`);
    const initial = pickBookDraft(market, side, index, "price", this.draft(code, side).quantityText, 0n);
    this.edit(code, side, { priceMode: "fixed", priceText: initial.priceText, orderKind: "limit" });
    this.edit(code, side, pickBookDraft(market, side, index, field, initial.quantityText, field === "price" ? 0n : this.capacity(code, side)));
  }
  jobs(): readonly RepeatingTrade[] { return [...this.repeating.values()]; }
  busy(code: string, side: TradeSide) { return this.pending.has(this.key(code, side)); }
  error(code: string, side: TradeSide, draft: TradeDraft = this.draft(code, side)): string | null {
    return this.validation(code, side, draft)?.message ?? null;
  }
  validation(code: string, side: TradeSide, draft: TradeDraft = this.draft(code, side)): { field: "price" | "quantity" | "form"; message: string } | null {
    let field: "price" | "quantity" | "form" = "form";
    try {
      const snapshot = this.snapshot(), account = snapshot.accounts[0];
      const spec = this.options.setup().stocks.find(stock => stock.code === code); if (!spec || !account) throw new Error("缺少当前股票规则或玩家账户");
      field = "quantity";
      const qty = parseShareQuantity(yuanTextToCents(draft.quantityText));
      const position = account.positions[code];
      const pending = this.reservations.filter(item => item.code === code && item.side === "Sell").reduce((sum, item) => sum + item.qty, 0);
      const sellable = Math.max(0, (position ? position.qty - position.t1_locked : 0) - (account.reserved_sell_qty[code] ?? 0) - pending);
      validateAShareQuantity(side, qty, sellable);
      field = "price"; this.price(code, side, draft);
      field = "quantity";
      if (side === "Buy" && BigInt(qty) / 100n > this.capacity(code, side, draft)) throw new Error("可用资金不足（已计入费用及挂单占用）");
      field = "form";
      if (snapshot.phase === "PreOpen") throw new Error("当前为开盘前等待阶段，暂不接受新申报");
      if (draft.orderKind === "market" && snapshot.phase !== "Continuous") throw new Error("集合竞价仅接受限价委托");
      return null;
    } catch (error) { return { field, message: error instanceof Error ? error.message : String(error) }; }
  }
  async submit(code: string, side: TradeSide): Promise<boolean> {
    return this.submitDraft(code, side, this.draft(code, side), status => this.setStatus(code, side, status));
  }
  /** 按同一票面逐笔提交委托；所有整手、可卖与资金预检与手动委托完全一致。 */
  private async submitDraft(code: string, side: TradeSide, draft: TradeDraft, report: (status: string) => void, count = 1): Promise<boolean> {
    const key = this.key(code, side);
    if (this.pending.has(key)) return false;
    const epoch = this.epoch;
    const requests: Promise<string | null>[] = [];
    let blocked = "";
    this.pending.add(key);
    try {
      // 同一次行情交付内完成整批入队。逐笔预留，后面的委托只能使用剩余资源。
      for (let index = 0; index < count; index++) {
        const error = this.error(code, side, draft);
        if (error) {
          blocked = `等待：${error}`;
          break;
        }
        requests.push(this.enqueue(code, side, draft));
      }
      this.changed();
      const results = await Promise.all(requests);
      if (epoch !== this.epoch) return false;
      const failures = results.filter(result => result !== null);
      const submitted = results.length - failures.length;
      const detail = [...failures, blocked].filter(Boolean).join("；");
      const progress = count > 1 ? `已提交 ${submitted}/${count} 笔` : "已提交";
      report(detail ? (count > 1 ? `${progress}，${detail}` : detail) : `${progress}，等待引擎受理`);
      return submitted === count;
    } finally {
      if (epoch === this.epoch) {
        this.pending.delete(key);
        // 若异步提交期间行情 tick 或 seq 已推进，advance() 曾因 pending 标志跳过清理；此处必须立即补清过期预占，防止僵尸预占永久锁死可用资金。
        const latest = this.options.snapshot();
        if (latest) this.pruneExpiredReservations(latest.tick, latest.seq);
        this.changed();
      }
    }
  }
  private pruneExpiredReservations(currentTick: number, currentSeq?: string): boolean {
    let removed = false;
    for (let index = this.reservations.length - 1; index >= 0; index--) {
      const item = this.reservations[index]!;
      // 与 TLA+ 规约 QuickTradingReservation.PruneStale 一致：仅保留当前时间线代际与当前权威 (tick, seq) 的预占，
      // 过期、同拍快照刷新（seq 递增）、回退及 ABA 残留一律清除。
      const staleSeq = currentSeq !== undefined && item.seq !== currentSeq;
      if ((item.timelineVersion !== this.timelineVersion || item.tick !== currentTick || staleSeq) && !this.pending.has(this.key(item.code, item.side))) {
        this.reservations.splice(index, 1);
        removed = true;
      }
    }
    return removed;
  }
  private async enqueue(code: string, side: TradeSide, draft: TradeDraft): Promise<string | null> {
    const qty = parseShareQuantity(yuanTextToCents(draft.quantityText));
    const price = this.price(code, side, draft);
    const intent: Intent = draft.orderKind === "market" ? { PlaceMarket: { code, side, qty } } : { PlaceLimit: { code, side, qty, price: draft.priceMode === "highest" ? "Highest" : draft.priceMode === "lowest" ? "Lowest" : { Fixed: price } } };
    const cash = side === "Buy" ? buyReservation(moneyToBigInt(price) * BigInt(qty), this.options.setup().config) : 0n;
    const snap = this.snapshot();
    const reservation = { timelineVersion: this.timelineVersion, tick: snap.tick, seq: snap.seq, code, side, qty, cash };
    this.reservations.push(reservation);
    try {
      await this.options.submit(intent);
      return null;
    } catch (error) {
      const index = this.reservations.indexOf(reservation);
      if (index >= 0) this.reservations.splice(index, 1);
      return `下单失败：${error instanceof Error ? error.message : String(error)}`;
    }
  }
  private setStatus(code: string, side: TradeSide, status: string) { this.statuses.set(this.key(code, side), status); const job = this.repeating.get(this.key(code, side)); if (job) job.status = status; this.changed(); }
  toggleAuto(code: string, side: TradeSide) {
    const key = this.key(code, side), old = this.repeating.get(key);
    if (old?.enabled) { old.enabled = false; old.status = "自动已停止，已有挂单保留"; }
    else this.repeating.set(key, { code, side, enabled: true, status: "自动已开启，等待游戏时间到期", nextSecond: tradingSecond(this.snapshot().tick, this.options.setup(), this.snapshot().day_timing?.day_start_tick, this.snapshot().day_timing ? this.snapshot().day : undefined) + this.draft(code, side).interval });
    this.changed();
  }
  splitJobs(): readonly SplitJob[] { return [...this.splits.values()]; }
  /** 创建拆单任务；价格方式取当前票面并冻结，首笔在下一次游戏进度推进时提交。 */
  startSplit(input: { code: string; side: TradeSide } & SplitPlanInput & { waitForWorking: boolean }): SplitJob {
    const check = checkSplitPlan(input);
    if (!check.ok) throw new Error(check.message);
    if (!this.options.setup().stocks.some(stock => stock.code === input.code)) throw new Error(`缺少 ${input.code} 的交易规则`);
    const { priceMode, priceText, orderKind } = this.draft(input.code, input.side);
    const job: SplitJob = {
      id: ++this.splitSequence,
      plan: { code: input.code, side: input.side, totalLots: check.totalLots, sliceLots: check.sliceLots, intervalSeconds: check.intervalSeconds, waitForWorking: input.waitForWorking, pricing: { priceMode, priceText, orderKind } },
      submittedLots: 0, submissions: 0, status: "running", awaitingOutcome: false,
      nextSecond: tradingSecond(this.snapshot().tick, this.options.setup(), this.snapshot().day_timing?.day_start_tick, this.snapshot().day_timing ? this.snapshot().day : undefined),
      message: "已创建，等待游戏时间推进",
    };
    this.splits.set(job.id, job);
    this.changed();
    return job;
  }
  private splitJob(id: number): SplitJob { const job = this.splits.get(id); if (!job) throw new Error(`拆单任务 #${id} 不存在`); return job; }
  pauseSplit(id: number) {
    const job = this.splitJob(id);
    if (job.status !== "running") throw new Error(`拆单任务 #${id} ${SPLIT_STATUS_LABELS[job.status]}，不能暂停`);
    job.status = "paused"; job.message = "已暂停；已提交的挂单保留"; this.changed();
  }
  resumeSplit(id: number) {
    const job = this.splitJob(id);
    if (job.status !== "paused") throw new Error(`拆单任务 #${id} ${SPLIT_STATUS_LABELS[job.status]}，不能恢复`);
    job.status = "running"; job.message = "已恢复，等待游戏时间推进"; this.changed();
  }
  stopSplit(id: number) {
    const job = this.splitJob(id);
    if (job.status === "completed" || job.status === "stopped") throw new Error(`拆单任务 #${id} ${SPLIT_STATUS_LABELS[job.status]}`);
    job.status = "stopped"; job.message = "已停止；已提交的挂单保留，需要时请手动撤单"; this.changed();
  }
  removeSplit(id: number) {
    const job = this.splitJob(id);
    if (job.status === "running" || job.status === "paused") throw new Error(`拆单任务 #${id} 仍在${SPLIT_STATUS_LABELS[job.status]}，请先停止`);
    this.splits.delete(id); this.changed();
  }
  async advance(snapshot: Snapshot, observation?: SplitObservation) {
    const epoch = this.epoch;
    // 若跨日/读档导致 tick 回退，重置游标并清空已失效的旧预占，避免 advance 永远提前返回；同时保留自动单开关。
    if (snapshot.tick < this.lastTick) {
      this.timelineVersion += 1;
      this.lastTick = snapshot.tick;
      const resetNow = tradingSecond(snapshot.tick, this.options.setup(), snapshot.day_timing?.day_start_tick, snapshot.day_timing ? snapshot.day : undefined);
      for (const job of this.repeating.values()) {
        if (job.enabled) job.nextSecond = resetNow;
      }
      this.pruneExpiredReservations(snapshot.tick, snapshot.seq);
      this.changed();
      return;
    }
    const pruned = this.pruneExpiredReservations(snapshot.tick, snapshot.seq);
    if (snapshot.tick <= this.lastTick) {
      if (pruned) this.changed();
      return;
    }
    this.lastTick = snapshot.tick;
    const now = tradingSecond(snapshot.tick, this.options.setup(), snapshot.day_timing?.day_start_tick, snapshot.day_timing ? snapshot.day : undefined);
    for (const job of this.splits.values()) if (job.awaitingOutcome && observation?.facts?.some(fact => outcomeMatches(job, fact))) job.awaitingOutcome = false;
    // 同一交付跨多个间隔时仅用最新权威资源执行一次，不补造过去时点的委托。
    // 自动单仅在连续竞价期（Continuous）触发；集合竞价及盘前不参与，但保持开关开启并在连续竞价自动恢复。
    for (const job of this.repeating.values()) if (job.enabled && !this.busy(job.code, job.side)) {
      if (snapshot.phase !== "Continuous") {
        job.nextSecond = now;
        const pausedStatus = "集合竞价/非连续竞价时段暂停，连续竞价自动恢复";
        if (job.status !== pausedStatus) this.setStatus(job.code, job.side, pausedStatus);
        continue;
      }
      if (now < job.nextSecond) continue;
      if (!this.options.autoAllowed()) return;
      const draft = this.draft(job.code, job.side);
      job.nextSecond = now + draft.interval;
      await this.submitDraft(job.code, job.side, draft, status => {
        if (job.enabled) this.setStatus(job.code, job.side, status);
      }, draft.multiplier);
      if (epoch !== this.epoch || snapshot.tick !== this.lastTick) return;
    }
    for (const job of this.splits.values()) {
      const workingOrders = observation?.workingOrders;
      const workingCount = workingOrders === undefined || workingOrders === null ? null : workingOrders.filter(order => order.code === job.plan.code && order.side === job.plan.side).length;
      const decision = decideSplit(job, { nowSecond: now, workingCount, busy: this.busy(job.plan.code, job.plan.side) });
      if (decision.kind === "idle" || decision.kind === "wait-time") continue;
      if (decision.kind !== "submit") { if (job.message !== SPLIT_WAIT_MESSAGES[decision.kind]) { job.message = SPLIT_WAIT_MESSAGES[decision.kind]; this.changed(); } continue; }
      if (!this.options.autoAllowed()) return;
      job.nextSecond = now + job.plan.intervalSeconds;
      const draft: TradeDraft = { ...job.plan.pricing, quantityText: String(decision.lots), interval: job.plan.intervalSeconds };
      let report = "";
      const ok = await this.submitDraft(job.plan.code, job.plan.side, draft, status => { report = status; });
      if (epoch !== this.epoch) return;
      if (ok) {
        job.submittedLots += decision.lots; job.submissions += 1; job.awaitingOutcome = true;
        if (job.submittedLots >= job.plan.totalLots) { job.status = "completed"; job.message = `已全部提交 ${job.plan.totalLots} 手（共 ${job.submissions} 笔）；成交以引擎回报为准`; }
        else job.message = `第 ${job.submissions} 笔 ${decision.lots} 手已提交，等待引擎受理`;
      } else {
        job.message = report.length > 0 ? report : "上一笔仍在提交中，稍后再试";
      }
      this.changed();
    }
  }
  async cancelAll(orders: readonly { code: string; id: number }[]): Promise<void> {
    const epoch = this.epoch;
    const failures: string[] = [];
    for (const order of orders) {
      if (epoch !== this.epoch) throw new Error("游戏会话已发生变化，剩余撤单请求已停止；请核对当前挂单");
      try { await this.options.submit({ Cancel: { code: order.code, id: order.id } }); } catch (error) { failures.push(`#${order.id}：${error instanceof Error ? error.message : String(error)}`); }
    }
    if (epoch !== this.epoch) throw new Error("游戏会话已发生变化，请核对当前挂单");
    const latest = this.options.snapshot();
    if (latest && this.pruneExpiredReservations(latest.tick, latest.seq)) this.changed();
    if (failures.length) throw new Error(`部分撤单请求未提交：${failures.join("；")}`);
  }
  reset() { this.epoch += 1; this.timelineVersion += 1; this.drafts.clear(); this.statuses.clear(); this.repeating.clear(); this.splits.clear(); this.pending.clear(); this.reservations.length = 0; this.lastTick = -1; this.changed(); }
}
