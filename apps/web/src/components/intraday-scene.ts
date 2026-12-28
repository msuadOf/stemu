import { auctionContinuousJoin, auctionDisplayPoints } from "./intraday-auction-display.ts";
import { centsToYuanText, moneyToChartNumber } from "../utils/money.ts";
import type { Cents } from "../types/engine.ts";
import { intradayAverageYuan, intradayChartX, symmetricIntradayScale, type MobileIntradayProjection } from "../market/market-model.ts";
import { parseIndicatorResults, type IndicatorResultState } from "../market/indicator-results.ts";
import type { PriceChartIndicator } from "./price-chart-runtime.ts";

/** 归一化坐标点：x、y 均在 0–100 的绘图空间内，与原 SVG viewBox 完全一致。 */
export interface ScenePoint { readonly x: number; readonly y: number }

export interface SceneVolumeMark {
  readonly x: number;
  /** 柱高（0–100），0 表示该槽位没有成交量。 */
  readonly height: number;
  readonly buy: boolean;
  readonly phase: "auction" | "continuous";
  readonly time: number;
  readonly volume: number;
}

export interface SceneIndicatorLine { readonly name: string; readonly color: string; readonly points: readonly ScenePoint[] }
export interface SceneHistogramBar { readonly x: number; readonly y0: number; readonly y1: number; readonly positive: boolean }

export type IntradaySecondaryScene =
  | { readonly kind: "none" }
  | { readonly kind: "volume"; readonly marks: readonly SceneVolumeMark[]; readonly auctionMax: number; readonly continuousMax: number }
  | { readonly kind: "indicator"; readonly name: "MACD" | "KDJ"; readonly lines: readonly SceneIndicatorLine[]; readonly histogram: readonly SceneHistogramBar[] }
  | { readonly kind: "pending"; readonly name: "MACD" | "KDJ" };

/** 分时图单帧场景：纯数据，供 Canvas 绘制与 DOM 刻度共用，不持有任何浏览器对象。 */
export interface IntradayScene {
  /** 投影签名（日、阶段、最新分钟、价、量），用于诊断属性。 */
  readonly signature: string;
  readonly indicator: PriceChartIndicator;
  /** 昨收的精确元文本（由分值直接格式化，不由近似坐标反算）。 */
  readonly lastCloseText: string;
  readonly close: number;
  readonly high: number;
  readonly low: number;
  /** 五条水平刻度，index 2 恒为昨收（0% 轴）。 */
  readonly rows: readonly { readonly y: number; readonly value: number }[];
  readonly empty: boolean;
  readonly hasAuction: boolean;
  readonly auctionLine: readonly ScenePoint[];
  /** 竞价指示价或可匹配量更新点；不代表已成交。 */
  readonly auctionUpdates: readonly ScenePoint[];
  readonly sessionJoin: readonly ScenePoint[];
  readonly priceLine: readonly ScenePoint[];
  /** 宽基 ETF 实时参考净值（IOPV）折线，以紫色线叠加在主分时图上。 */
  readonly iopvLine: readonly ScenePoint[];
  readonly averageLine: readonly ScenePoint[];
  readonly secondary: IntradaySecondaryScene;
}

export interface IntradaySceneInput {
  readonly projection: MobileIntradayProjection;
  readonly lastClose: Cents;
  readonly dayRange?: Readonly<{ high: number; low: number; volume?: number }>;
  readonly indicator: PriceChartIndicator;
  readonly result: IndicatorResultState;
  readonly averagePoints?: readonly { time: number; value: number }[];
  /**
   * MACD / KDJ 结果对应的分钟点（与 result 同长度）。实时绘制时价格序列可能比指标结果多出
   * 正在形成的新分钟；缺省为投影的可见分钟点。
   */
  readonly indicatorPoints?: readonly { readonly time: number }[];
}

const MACD_COLORS = { dif: "#c35670", dea: "#467db9" } as const;
const KDJ_COLORS = { k: "#ac7b00", d: "#9b58b5", j: "#328450" } as const;

/**
 * 由共享行情投影计算分时场景。
 * 0% 轴固定居中，价域复用移动端的对称价域；当日权威 OHLC 只有在真实成交量为正时才纳入价域，
 * 避免零成交占位污染竞价价域。
 */
export function buildIntradayScene({ projection: p, lastClose, dayRange, indicator, result, averagePoints = [], indicatorPoints }: IntradaySceneInput): IntradayScene {
  const close = moneyToChartNumber(lastClose) / 100;
  const auction = auctionDisplayPoints(p.visibleAuctionPoints, close);
  const prices = [...auction, ...p.visiblePoints].map(point => point.value);
  for (const point of p.visiblePoints) {
    if (point.iopv !== undefined && Number.isFinite(point.iopv) && point.iopv > 0) {
      prices.push(point.iopv);
    }
  }
  for (const point of averagePoints) {
    intradayChartX({ phase: "continuous", minute: point.time });
    if (!Number.isFinite(point.value) || point.value <= 0) throw new Error("分时均价绘图必须使用真实有限正价");
    prices.push(point.value);
  }
  if (dayRange && dayRange.volume !== undefined && dayRange.volume > 0) prices.push(dayRange.high, dayRange.low);
  const { top: high, bottom: low } = symmetricIntradayScale(prices, close, 0);
  const priceY = (value: number) => value === close ? 50 : (high - value) / (high - low) * 100;
  const rows = [0, 1, 2, 3, 4].map(index => ({ y: index * 25, value: index === 2 ? close : high - (high - low) * index / 4 }));
  const points = p.visiblePoints;
  const continuousX = (minute: number) => intradayChartX({ phase: "continuous", minute });
  const secondary = buildSecondary(p, indicator, result, indicatorPoints ?? p.visiblePoints);
  return {
    signature: p.signature,
    indicator,
    lastCloseText: centsToYuanText(lastClose),
    close,
    high,
    low,
    rows,
    empty: p.visiblePoints.length === 0 && p.visibleAuctionPricePoints.length === 0,
    hasAuction: auction.length > 0,
    auctionLine: auction.map(point => ({ x: intradayChartX({ phase: "auction", minute: point.time }), y: priceY(point.value) })),
    auctionUpdates: auction.filter(point => point.updated).map(point => ({ x: intradayChartX({ phase: "auction", minute: point.time }), y: priceY(point.value) })),
    sessionJoin: auctionContinuousJoin(auction, points).map(point => ({ x: point.x, y: priceY(point.value) })),
    priceLine: points.map(point => ({ x: continuousX(point.time), y: priceY(point.value) })),
    iopvLine: points.flatMap(point => point.iopv !== undefined && Number.isFinite(point.iopv) && point.iopv > 0
      ? [{ x: continuousX(point.time), y: priceY(point.iopv) }]
      : []),
    averageLine: indicator === "intradayAverage" ? averagePoints.map(point => ({ x: continuousX(point.time), y: priceY(point.value) })) : [],
    secondary,
  };
}

function buildSecondary(p: MobileIntradayProjection, indicator: PriceChartIndicator, result: IndicatorResultState, points: readonly { readonly time: number }[]): IntradaySecondaryScene {
  if (indicator === "none" || indicator === "intradayAverage") return { kind: "none" };
  if (indicator === "volume") {
    return {
      kind: "volume",
      auctionMax: p.volumeScale.auctionMax,
      continuousMax: p.volumeScale.continuousMax,
      marks: p.volumeMarks().map(mark => ({ x: mark.x, height: mark.height, buy: mark.buy === true, phase: mark.phase, time: mark.time, volume: mark.volume ?? 0 })),
    };
  }
  const name = indicator === "macd" ? "MACD" : "KDJ";
  if (result.kind !== "ready") return { kind: "pending", name };
  const ready = parseIndicatorResults(result.value, points.length, 0);
  const lines = indicator === "macd"
    ? [{ name: "DIF", values: ready.macd.dif, color: MACD_COLORS.dif }, { name: "DEA", values: ready.macd.dea, color: MACD_COLORS.dea }]
    : [{ name: "K", values: ready.priceKdj.k, color: KDJ_COLORS.k }, { name: "D", values: ready.priceKdj.d, color: KDJ_COLORS.d }, { name: "J", values: ready.priceKdj.j, color: KDJ_COLORS.j }];
  const histogramValues = indicator === "macd" ? ready.macd.histogram : [];
  const values = [...lines.flatMap(line => line.values), ...histogramValues];
  const min = Math.min(0, ...values);
  const max = Math.max(0, ...values);
  const indicatorY = (value: number) => max === min ? 50 : 95 - (value - min) / (max - min) * 90;
  const x = (index: number) => {
    const point = points[index];
    if (point === undefined) throw new Error(`分时指标第 ${index} 项缺少对应分钟价格`);
    return intradayChartX({ phase: "continuous", minute: point.time });
  };
  return {
    kind: "indicator",
    name,
    lines: lines.map(line => ({ name: line.name, color: line.color, points: line.values.map((value, index) => ({ x: x(index), y: indicatorY(value) })) })),
    histogram: histogramValues.map((value, index) => ({ x: x(index), y0: indicatorY(0), y1: indicatorY(value), positive: value >= 0 })),
  };
}

/** 在量柱中查找距离归一化横坐标最近的有量槽位，用于悬停读数。 */
export function nearestVolumeMark(marks: readonly SceneVolumeMark[], x: number, tolerance = 1): SceneVolumeMark | null {
  if (!Number.isFinite(x)) throw new Error("悬停横坐标必须是有限数");
  let best: SceneVolumeMark | null = null;
  for (const mark of marks) {
    if (mark.volume <= 0) continue;
    const distance = Math.abs(mark.x - x);
    if (distance <= tolerance && (best === null || distance < Math.abs(best.x - x))) best = mark;
  }
  return best;
}

/** 前端分时均价：按每个分钟点的真实累计成交额与成交股数计算；缺统计或无成交的点不画。 */
export function frontendIntradayAverage(points: readonly { readonly time: number; readonly cumulativeTurnoverCents?: string; readonly cumulativeVolumeShares?: number }[]): { time: number; value: number }[] {
  return points.flatMap(point => {
    if (point.cumulativeTurnoverCents === undefined || point.cumulativeVolumeShares === undefined) return [];
    const value = intradayAverageYuan(point.cumulativeTurnoverCents, point.cumulativeVolumeShares);
    return value === null ? [] : [{ time: point.time, value }];
  });
}

/** 静态刻度与说明文字的比较键：只有键变化才需要让 React 重新渲染刻度层。 */
export function intradayLabelKey(scene: IntradayScene): string {
  const secondary = scene.secondary;
  const caption = secondary.kind === "volume" ? `v:${secondary.auctionMax}:${secondary.continuousMax}` : secondary.kind === "indicator" ? `i:${secondary.lines.map(line => line.name).join("/")}` : secondary.kind;
  return [scene.indicator, scene.lastCloseText, scene.empty, scene.hasAuction, caption, ...scene.rows.map(row => row.value.toFixed(2))].join("|");
}

/** 同一动画帧内多个图层共享一次场景计算。 */
export class FrameSceneCache<T> {
  private frame = Number.NaN;
  private value: T | null = null;
  get(frameTime: number, compute: () => T): T {
    if (this.value === null || frameTime !== this.frame) { this.value = compute(); this.frame = frameTime; }
    return this.value;
  }
}
