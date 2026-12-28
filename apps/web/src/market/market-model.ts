export { buildFiveLevelBook, orderBookDepthPercent } from "./order-book.ts";
import { moneyToChartNumber, subtractMoney, ratioMoney } from "../utils/money.ts";
import type { IndicatorResultState } from "../components/useIndicatorResults.ts";
import type { TradeEvent, MarketSnap } from "../types/engine.ts";
import type { AuctionPoint } from "./intraday-points.ts";
import { candleBodyPrices, candleWickPrices, chartSlotGeometry, klineWindow,
  type ChartSlotGeometry, type KlineViewport, type KlineWindow } from "./kline-geometry.ts";
export * from "./kline-geometry.ts";
export * from "./intraday-points.ts";
import type { KlinePoint, PricePoint } from "../components/PriceChart";
import { AUCTION_VOLUME_LINES_PER_MINUTE, CALL_AUCTION_ENTRY_MINUTES, TRADING_MINUTES_PER_DAY } from "../config/defaults.ts";
import { formatSharesAsLots } from "../utils/format.ts";
export { aggregateCandles } from "./calendar-candles.ts";
import { TradingTimeline, DEFAULT_TRADING_TIMELINE, type TradingTiming } from "../components/trading-timeline.ts";

export { AUCTION_VOLUME_LINES_PER_MINUTE, CALL_AUCTION_ENTRY_MINUTES } from "../config/defaults.ts";

/** 将真实日累计成交额分与股数保留到分时图坐标边界才转为近似元数。 */
export function intradayAverageYuan(turnoverCents: string, volumeShares: number): number | null {
  if (!/^(0|[1-9]\d*)$/.test(turnoverCents)) {
    throw new RangeError(`分时成交额必须是规范十进制分字符串，收到 ${turnoverCents}`);
  }
  if (!Number.isSafeInteger(volumeShares) || volumeShares < 0) {
    throw new RangeError(`分时成交股数必须是非负安全整数，收到 ${String(volumeShares)}`);
  }
  const turnover = BigInt(turnoverCents);
  if (volumeShares === 0) {
    if (turnover !== 0n) throw new RangeError("分时无成交股数时累计成交额必须为零");
    return null;
  }
  if (turnover === 0n) throw new RangeError("分时存在成交股数时累计成交额必须为正数");
  const divisor = BigInt(volumeShares) * 100n;
  const chartScale = 100_000_000n;
  return Number((turnover * chartScale + divisor / 2n) / divisor) / Number(chartScale);
}

export type MobileMarketView = "watchlist" | "holdings";
/** A 股涨跌幅：当前价相对上一交易日收盘价。首日或异常零基准显示 0。 */
export function priceChangePercent(lastPrice: string, previousClose: string): number {
  return previousClose === "0" ? 0 : ratioMoney(subtractMoney(lastPrice, previousClose), previousClose) * 100;
}

/** A 股逐笔成交按手展示；非整手数量保留两位精度，不能四舍五入成 0。 */
export function formatTradeLots(shares: number, lotSize = 100): string {
  return formatSharesAsLots(shares, lotSize);
}

export interface SymmetricIntradayScale {
  top: number;
  bottom: number;
  topPercent: number;
  bottomPercent: number;
}

/**
 * 详情分时图以昨收为 0% 中轴，上下使用同一价格距离。
 * 集合竞价和连续竞价的全部有效价格都必须传入，任何一侧的极值都会同步扩展另一侧。
 */
export function symmetricIntradayScale(
  values: readonly number[],
  previousClose: number,
  paddingRatio = 0.04,
): SymmetricIntradayScale {
  if (!Number.isFinite(previousClose) || previousClose <= 0) {
    throw new RangeError(`分时图昨收必须是有限正数，收到 ${String(previousClose)}`);
  }
  if (!Number.isFinite(paddingRatio) || paddingRatio < 0) {
    throw new RangeError(`分时图留白比例必须是非负有限数，收到 ${String(paddingRatio)}`);
  }
  for (const value of values) {
    if (!Number.isFinite(value) || value <= 0) {
      throw new RangeError(`分时图价格必须是有限正数，收到 ${String(value)}`);
    }
  }
  const largestDeviation = values.reduce(
    (largest, value) => Math.max(largest, Math.abs(value - previousClose)),
    0,
  );
  const distance = Math.max(largestDeviation, previousClose * 0.006) * (1 + paddingRatio);
  const percent = distance / previousClose * 100;
  return {
    top: previousClose + distance,
    bottom: previousClose - distance,
    topPercent: percent,
    bottomPercent: -percent,
  };
}

const AUCTION_AXIS_END = 16;
/** 固定横轴：集合竞价占左侧 16%，连续竞价压缩午休并等距铺满剩余区域。 */
export function intradayChartX(point: { phase: "auction" | "continuous"; minute: number }): number {
  if (!Number.isSafeInteger(point.minute)) {
    throw new RangeError(`分时槽位必须是安全整数，收到 ${String(point.minute)}`);
  }
  if (point.phase === "auction") {
    const auctionSlotCount = CALL_AUCTION_ENTRY_MINUTES * AUCTION_VOLUME_LINES_PER_MINUTE;
    if (point.minute < 0 || point.minute >= auctionSlotCount) {
      throw new RangeError(`集合竞价细线槽必须在 0-${auctionSlotCount - 1}，收到 ${point.minute}`);
    }
    return point.minute / (auctionSlotCount - 1) * AUCTION_AXIS_END;
  }
  if (point.minute < 0 || point.minute >= TRADING_MINUTES_PER_DAY) {
    throw new RangeError(`连续竞价分钟必须在 0-${TRADING_MINUTES_PER_DAY - 1}，收到 ${point.minute}`);
  }
  return AUCTION_AXIS_END + point.minute / (TRADING_MINUTES_PER_DAY - 1) * (100 - AUCTION_AXIS_END);
}

export interface IntradayVolumeScale {
  auctionMax: number;
  continuousMax: number;
}

/**
 * 集合竞价量是累计值，连续竞价量是每分钟增量，二者不能共用绝对最大值。
 * 两个阶段分别以当前已有最高柱为 100%，随真实数据自适应各自的纵轴。
 */
export function intradayVolumeScale(
  auctionVolumes: readonly number[],
  continuousVolumes: readonly number[],
): IntradayVolumeScale {
  const assertVolumes = (phase: string, volumes: readonly number[]) => {
    for (const volume of volumes) {
      if (!Number.isFinite(volume) || volume < 0) {
        throw new RangeError(`${phase}分时量必须是非负有限数，收到 ${String(volume)}`);
      }
    }
  };
  assertVolumes("集合竞价", auctionVolumes);
  assertVolumes("连续竞价", continuousVolumes);
  return {
    auctionMax: Math.max(1, ...auctionVolumes),
    continuousMax: Math.max(1, ...continuousVolumes),
  };
}

/**
 * 以引擎快照为行情真源；默认配置仅决定熟悉股票的显示顺序。
 * 引擎运行时新增的证券会稳定追加，而不是被静态 STOCK_LIST 丢弃。
 */
export function marketCodesForView(
  marketCodes: readonly string[],
  preferredOrder: readonly string[],
  view: MobileMarketView,
  heldCodes: ReadonlySet<string>,
): string[] {
  const available = new Set(marketCodes);
  const preferred = preferredOrder.filter((code) => available.delete(code));
  const ordered = [...preferred, ...Array.from(available).sort()];
  return view === "holdings" ? ordered.filter((code) => heldCodes.has(code)) : ordered;
}

function sparklineSlotX(time: number, width: number): number {
  if (!Number.isSafeInteger(time) || time < 0 || time >= TRADING_MINUTES_PER_DAY) {
    throw new RangeError(`迷你走势图分钟槽位必须在 0-${TRADING_MINUTES_PER_DAY - 1}，收到 ${String(time)}`);
  }
  return Number((time * width / (TRADING_MINUTES_PER_DAY - 1)).toFixed(2));
}

/** 把真实分钟价格放入全天固定槽位；不足两个点时不伪造曲线。 */
export function sparklinePoints(points: readonly PricePoint[], width = 64, height = 48): string {
  if (points.length < 2) return "";
  const values = points.map((point) => point.value);
  const min = Math.min(...values);
  const max = Math.max(...values);
  const range = max - min;
  return points.map((point) => {
    const x = sparklineSlotX(point.time, width);
    const y = range === 0 ? height / 2 : (max - point.value) / range * height;
    return `${x},${Number(y.toFixed(2))}`;
  }).join(" ");
}

export interface SparklineGeometry {
  linePoints: string;
  areaPoints: string;
  axisY: number;
}

/**
 * 以昨收为居中的0%轴，复用详情图的对称价域并保留12%留白。
 */
export function sparklineGeometry(points: readonly PricePoint[], baseline: number, width = 64, height = 48): SparklineGeometry {
  if (!Number.isFinite(baseline)) throw new RangeError("迷你走势图基准价必须是有限数值");
  if (!Number.isFinite(width) || width <= 0 || !Number.isFinite(height) || height <= 0) {
    throw new RangeError("迷你走势图尺寸必须是有限正数");
  }
  if (points.length < 2) return { linePoints: "", areaPoints: "", axisY: height / 2 };

  const values = points.map((point) => point.value);
  const rawMin = Math.min(baseline, ...values);
  const rawMax = Math.max(baseline, ...values);
  const rawRange = rawMax - rawMin;
  if (rawRange === 0) {
    const axisY = Number((height / 2).toFixed(2));
    const pointCoordinates = points.map((point) => ({ x: sparklineSlotX(point.time, width), y: axisY }));
    const linePoints = pointCoordinates.map(({ x, y }) => `${x},${y}`).join(" ");
    const firstX = pointCoordinates[0].x;
    const lastX = pointCoordinates.at(-1)!.x;
    return { linePoints, areaPoints: `${firstX},${axisY} ${linePoints} ${lastX},${axisY}`, axisY };
  }

  const { bottom: min, top: max } = symmetricIntradayScale(values, baseline, 0.12);
  const range = max - min;
  const y = (value: number) => Number((((max - value) / range) * height).toFixed(2));
  const axisY = height / 2;
  const pointCoordinates = points.map((point) => ({ x: sparklineSlotX(point.time, width), y: y(point.value) }));
  const linePoints = pointCoordinates.map(({ x, y: pointY }) => `${x},${pointY}`).join(" ");
  const firstX = pointCoordinates[0].x;
  const lastX = pointCoordinates.at(-1)!.x;
  return { linePoints, areaPoints: `${firstX},${axisY} ${linePoints} ${lastX},${axisY}`, axisY };
}

export function tradingDayProgress(elapsedMinutes: number, totalMinutes: number): number {
  if (!Number.isFinite(totalMinutes) || totalMinutes <= 0) {
    throw new RangeError("totalMinutes 必须是正数");
  }
  return Math.min(1, Math.max(0, elapsedMinutes / totalMinutes));
}

/** A 股连续竞价时间；120 分钟后跳过午间休市。 */
export function formatTradingMinute(minute: number): string {
  const safeMinute = Math.min(239, Math.max(0, Math.floor(minute)));
  const total = safeMinute < 120 ? 9 * 60 + 30 + safeMinute : 13 * 60 + safeMinute - 120;
  const hours = Math.floor(total / 60);
  const minutes = total % 60;
  return `${String(hours).padStart(2, "0")}:${String(minutes).padStart(2, "0")}`;
}

/** 默认局每 tick 一秒；自定义 SessionSetup 沿用 engine civil 时间映射并跳过午休。 */
export function formatGameClock(tick: number, timing?: TradingTiming): string {
  return (timing === undefined ? DEFAULT_TRADING_TIMELINE : new TradingTimeline(timing)).clock(tick);
}

export function formatTradeTime(tick: number | undefined, timing?: TradingTiming): string {
  return (timing === undefined ? DEFAULT_TRADING_TIMELINE : new TradingTimeline(timing)).tradeTime(tick);
}

export interface MobileIntradayInputs {
  timeline?: TradingTimeline;
  market: Pick<MarketSnap, "last_close">;
  minutePoints: readonly PricePoint[];
  auctionPoints: readonly AuctionPoint[];
  trades: readonly TradeEvent[];
  activeDailyCandle?: Pick<KlinePoint, "volume" | "tradeStats">;
  elapsedMinutes: number;
  totalMinutes: number;
  gameDay: number;
  gameTick: number;
}

/** 单次 render 的分时投影；只借用行情事实，不维护跨 tick history。 */
export class MobileIntradayProjection {
  readonly visiblePoints: readonly Readonly<PricePoint>[];
  readonly visibleAuctionPoints: readonly Readonly<AuctionPoint>[];
  readonly visibleAuctionPricePoints: readonly Readonly<AuctionPoint & { value: number }>[];
  readonly scale: Readonly<SymmetricIntradayScale>;
  readonly volumeScale: Readonly<IntradayVolumeScale>;
  readonly progress: number;
  readonly displayedAverage: number | null;
  readonly averageUnavailableReason: string;
  readonly recentTrades: readonly Readonly<TradeEvent>[];
  readonly signature: string;
  readonly tradeTime: string;
  readonly clockTime: string;

  static fromInputs(inputs: MobileIntradayInputs): MobileIntradayProjection {
    return new MobileIntradayProjection(inputs);
  }

  private constructor(inputs: MobileIntradayInputs) {
    this.visiblePoints = inputs.minutePoints.slice(-inputs.totalMinutes);
    this.visibleAuctionPoints = inputs.auctionPoints.slice(-CALL_AUCTION_ENTRY_MINUTES * AUCTION_VOLUME_LINES_PER_MINUTE);
    this.visibleAuctionPricePoints = this.visibleAuctionPoints.filter(
      (point): point is Readonly<AuctionPoint & { value: number }> => point.value !== null,
    );
    const lastClose = moneyToChartNumber(inputs.market.last_close) / 100;
    this.scale = symmetricIntradayScale([...this.visibleAuctionPricePoints, ...this.visiblePoints].map(point => point.value), lastClose);
    this.volumeScale = intradayVolumeScale(this.visibleAuctionPoints.map(point => point.volume ?? 0), this.visiblePoints.map(point => point.volume ?? 0));
    this.progress = tradingDayProgress(this.visibleAuctionPoints.length / AUCTION_VOLUME_LINES_PER_MINUTE + inputs.elapsedMinutes, CALL_AUCTION_ENTRY_MINUTES + inputs.totalMinutes);
    const activeDailyCandle = inputs.activeDailyCandle;
    const stats = activeDailyCandle?.tradeStats;
    const volumeShares = activeDailyCandle?.volume;
    this.displayedAverage = stats === undefined || volumeShares === undefined
      ? null
      : intradayAverageYuan(stats.turnoverCents, volumeShares);
    this.averageUnavailableReason = stats === undefined
      ? "不支持（缺少真实成交额统计）"
      : volumeShares === undefined
        ? "不支持（缺少真实成交股数）"
        : this.displayedAverage === null ? "暂无成交" : "";
    this.recentTrades = inputs.trades.slice(0, 7);
    const latestPoint = this.visiblePoints.at(-1);
    const latestAuctionPoint = this.visibleAuctionPoints.at(-1);
    this.signature = latestPoint
      ? `${inputs.gameDay}:continuous:${latestPoint.time}:${latestPoint.value}:${latestPoint.volume ?? 0}`
      : latestAuctionPoint
        ? `${inputs.gameDay}:auction:${latestAuctionPoint.time}:${latestAuctionPoint.value}:${latestAuctionPoint.volume ?? 0}`
        : `${inputs.gameDay}:empty`;
    this.tradeTime = formatTradingMinute(Math.max(0, inputs.elapsedMinutes - 1));
    this.clockTime = (inputs.timeline === undefined ? DEFAULT_TRADING_TIMELINE : inputs.timeline).clock(inputs.gameTick).slice(0, 5);
  }

  priceY(value: number): number {
    return 8 + (this.scale.top - value) / (this.scale.top - this.scale.bottom) * 84;
  }

  auctionSegments(): readonly (readonly Readonly<AuctionPoint & { value: number }>[])[] {
    const segments: Readonly<AuctionPoint & { value: number }>[][] = [];
    let segment: Readonly<AuctionPoint & { value: number }>[] = [];
    for (const point of this.visibleAuctionPoints) {
      if (point.value === null) {
        if (segment.length > 0) segments.push(segment);
        segment = [];
      } else {
        segment.push({ ...point, value: point.value });
      }
    }
    if (segment.length > 0) segments.push(segment);
    return segments;
  }

  continuousLine(): string {
    return this.visiblePoints.map(point => `${intradayChartX({ phase: "continuous", minute: point.time })},${this.priceY(point.value)}`).join(" ");
  }

  averageLine(): string {
    return this.visiblePoints.flatMap(point => {
      if (point.cumulativeTurnoverCents === undefined || point.cumulativeVolumeShares === undefined) return [];
      const average = intradayAverageYuan(point.cumulativeTurnoverCents, point.cumulativeVolumeShares);
      return average === null ? [] : [`${intradayChartX({ phase: "continuous", minute: point.time })},${this.priceY(average)}`];
    }).join(" ");
  }

  volumeMarks() {
    return [
      ...this.visibleAuctionPoints.map(point => ({ ...point, phase: "auction" as const })),
      ...this.visiblePoints.map(point => ({ ...point, phase: "continuous" as const })),
    ].map(point => ({
      ...point,
      x: intradayChartX({ phase: point.phase, minute: point.time }),
      height: (point.volume ?? 0) === 0 ? 0 : Math.max(1, (point.volume ?? 0) / (point.phase === "auction" ? this.volumeScale.auctionMax : this.volumeScale.continuousMax) * 100),
    }));
  }
}

/** 共享当前 K 线、MA、成交量和 Rust KDJ 的只读窗口与 geometry。 */
export class MobileKlineProjection {
  readonly allCandles: readonly Readonly<KlinePoint>[];
  readonly visibleWindow: Readonly<KlineWindow>;
  readonly visibleCandles: readonly Readonly<KlinePoint>[];
  readonly kdj: { readonly k: readonly number[]; readonly d: readonly number[]; readonly j: readonly number[] } | null;
  readonly volumes: readonly number[];
  readonly latestSignature: string;
  readonly priceScale: Readonly<{ min: number; max: number }>;
  readonly indicatorScale: Readonly<{ min: number; max: number }>;
  readonly volumeMax: number;
  private readonly priceMax: number;
  private readonly priceRange: number;
  private readonly indicatorMin: number;
  private readonly indicatorRange: number;
  private readonly maxVolume: number;
  private readonly averages: ReadonlyMap<number, readonly number[]>;

  static fromInputs(allCandles: readonly KlinePoint[], viewport: KlineViewport, result: IndicatorResultState, overlayPrices: readonly number[] = []): MobileKlineProjection {
    return new MobileKlineProjection(allCandles, viewport, result, overlayPrices);
  }

  private constructor(allCandles: readonly KlinePoint[], viewport: KlineViewport, result: IndicatorResultState, overlayPrices: readonly number[]) {
    this.allCandles = allCandles;
    this.visibleWindow = klineWindow(allCandles.length, viewport.capacity, viewport.offsetFromEnd);
    const { start, end } = this.visibleWindow;
    this.visibleCandles = allCandles.slice(start, end);
    const values = [...this.visibleCandles.flatMap(candle => [candle.high, candle.low]), ...overlayPrices];
    const priceMax = values.length === 0 ? 0 : Math.max(...values);
    const priceMin = values.length === 0 ? 0 : Math.min(...values);
    // 近似绘图留白大于浮点间隔，极窄域不放大 MA 累加误差；真实 Cents 不变。
    const flatPadding = Math.max(.01, priceMax * Number.EPSILON * 4);
    const midpoint = priceMin + (priceMax - priceMin) / 2;
    this.priceScale = priceMax - priceMin < flatPadding ? { min: Math.max(0, midpoint - flatPadding), max: midpoint + flatPadding } : { min: priceMin, max: priceMax };
    this.priceMax = this.priceScale.max;
    this.priceRange = this.priceScale.max - this.priceScale.min;
    this.averages = new Map([5, 10, 20].map(days => [days, allCandles.map((_, index) => allCandles.slice(Math.max(0, index - days + 1), index + 1).reduce((sum, candle) => sum + candle.close, 0) / Math.min(days, index + 1)).slice(start, end)]));
    const completeKdj = result.kind === "ready" ? result.value.candleKdj : null;
    this.kdj = completeKdj === null ? null : { k: completeKdj.k.slice(start, end), d: completeKdj.d.slice(start, end), j: completeKdj.j.slice(start, end) };
    this.indicatorMin = this.kdj === null ? 0 : Math.min(0, ...this.kdj.j);
    const indicatorMax = this.kdj === null ? 100 : Math.max(100, ...this.kdj.j);
    this.indicatorScale = { min: this.indicatorMin, max: indicatorMax };
    this.indicatorRange = Math.max(1, indicatorMax - this.indicatorMin);
    this.volumes = this.visibleCandles.map(candle => candle.volume ?? 0);
    this.volumeMax = Math.max(0, ...this.volumes);
    this.maxVolume = Math.max(1, this.volumeMax);
    const latest = allCandles.at(-1);
    this.latestSignature = latest ? `${latest.time}:${latest.open}:${latest.high}:${latest.low}:${latest.close}:${latest.volume ?? 0}` : "empty";
  }

  priceY(value: number): number {
    return 8 + (this.priceMax - value) / this.priceRange * 166;
  }

  slotFor(index: number): ChartSlotGeometry {
    return chartSlotGeometry(index, this.visibleCandles.length, 390, this.visibleWindow.capacity);
  }

  candleBodyAndWick(index: number) {
    const slot = this.slotFor(index);
    const candle = this.visibleCandles[index];
    const body = candleBodyPrices(candle);
    const wick = candleWickPrices(candle);
    return { slot, rise: candle.close >= candle.open, body: { top: this.priceY(body.top), bottom: this.priceY(body.bottom) }, wick: {
      upper: { start: this.priceY(wick.upper.start), end: this.priceY(wick.upper.end) },
      lower: { start: this.priceY(wick.lower.start), end: this.priceY(wick.lower.end) },
    } };
  }

  movingAverage(days: 5 | 10 | 20): readonly number[] {
    const average = this.averages.get(days);
    if (average === undefined) throw new RangeError(`不支持的移动均线周期：${days}`);
    return average;
  }

  movingAverageLine(days: 5 | 10 | 20): string {
    return this.movingAverage(days).map((value, index) => `${this.slotFor(index).center},${this.priceY(value)}`).join(" ");
  }

  indicatorLine(series: readonly number[]): string {
    return series.map((value, index) => `${this.slotFor(index).center},${68 - (value - this.indicatorMin) / this.indicatorRange * 64}`).join(" ");
  }

  volumeMarks() {
    return this.volumes.map((volume, index) => ({ volume, slot: this.slotFor(index), height: volume === 0 ? 0 : Math.max(1, volume / this.maxVolume * 66), rise: this.visibleCandles[index].close >= this.visibleCandles[index].open }));
  }
}
