import { useMemo, useRef } from "react";
import type { KlinePoint, PricePoint } from "../components/PriceChart.tsx";
import { MobileIntradayProjection, type AuctionPoint } from "../mobile/market-model.ts";
import { useStore } from "react-redux";
import type { RootState } from "../store/store.ts";
import { TRADING_MINUTES_PER_DAY } from "../config/defaults.ts";
import type { TradingTimeline } from "../components/trading-timeline.ts";
import type { IntradayFeed } from "./intraday-feed.ts";

export interface LiveIntradayBase {
  readonly projection: MobileIntradayProjection;
  readonly lastClose: string;
  readonly dayRange: KlinePoint | undefined;
}

/** React 状态中同一证券已提交的分时序列（只在结构变化时更新）。 */
export interface CommittedIntraday { readonly minutePoints: readonly PricePoint[]; readonly auctionPoints: readonly AuctionPoint[] }

/** 已过分钟数口径：桌面沿用分钟点数，移动沿用“最新分钟序号 + 1”（与各自原有渲染一致）。 */
export type ElapsedMinutesRule = "point-count" | "latest-minute";
function elapsedMinutes(points: readonly { readonly time: number }[], rule: ElapsedMinutesRule): number {
  if (rule === "point-count") return points.length;
  const latest = points.at(-1)?.time;
  return latest === undefined ? 0 : Math.min(TRADING_MINUTES_PER_DAY, Math.floor(latest) + 1);
}

/**
 * 读取某证券的最新分时投影：序列来自行情帧通道，昨收与时钟来自 Redux 权威快照的当前值，
 * 当日 OHLC 来自行情运行时（getState 取所在 Provider 的 store，不读全局单例）。整个读取不触发 React 渲染，供 Canvas 在动画帧内调用。
 * 行情帧尚未发布该证券（例如快照直接安装、尚无协议批次）时，使用调用方 React 状态中同一证券的
 * 已提交序列，绝不画另一只证券的帧；快照缺少该证券时显式失败。
 */
export function readLiveIntraday(getState: () => RootState, feed: IntradayFeed, code: string, timeline: TradingTimeline, activeCandles: () => Readonly<Record<string, KlinePoint>>, committed: CommittedIntraday, rule: ElapsedMinutesRule = "point-count"): LiveIntradayBase {
  const published = feed.current();
  const frame = published.code === code ? published : committed;
  const snapshot = getState().snapshot.snapshot;
  const market = snapshot?.markets[code];
  if (snapshot === null || snapshot === undefined || market === undefined) throw new Error(`权威快照缺少 ${code} 的行情，无法绘制分时`);
  const dayRange = activeCandles()[code];
  const projection = MobileIntradayProjection.fromInputs({
    timeline,
    market,
    minutePoints: frame.minutePoints,
    auctionPoints: frame.auctionPoints,
    trades: [],
    activeDailyCandle: dayRange,
    elapsedMinutes: elapsedMinutes(frame.minutePoints, rule),
    totalMinutes: TRADING_MINUTES_PER_DAY,
    gameDay: snapshot.day,
    gameTick: snapshot.tick,
  });
  return { projection, lastClose: market.last_close, dayRange };
}

/** 稳定的实时分时数据源；证券、时间线或通道变化时才换新对象。已提交序列经 ref 读取最新值。 */
export function useLiveIntradayMarket(feed: IntradayFeed, code: string, timeline: TradingTimeline, activeCandles: () => Readonly<Record<string, KlinePoint>>, committed: CommittedIntraday, rule: ElapsedMinutesRule = "point-count") {
  const reduxStore = useStore<RootState>();
  const committedRef = useRef(committed);
  committedRef.current = committed;
  return useMemo(() => ({
    subscribe: feed.subscribe,
    readBase: () => readLiveIntraday(reduxStore.getState, feed, code, timeline, activeCandles, committedRef.current, rule),
  }), [reduxStore, feed, code, timeline, activeCandles, rule]);
}
