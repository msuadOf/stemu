import { auctionContinuousJoin, auctionDisplayPoints } from "../components/intraday-auction-display.ts";
import type { PriceLayerScene, MobileVolumeBar } from "../components/intraday-canvas-renderer.ts";
import { moneyToChartNumber } from "../utils/money.ts";
import type { Cents } from "../types/engine.ts";
import { intradayChartX, type MobileIntradayProjection } from "../market/market-model.ts";

/** 移动分时单帧场景：主图沿用投影的 8%–92% 价域，量柱为 0–100 百分比。 */
export interface MobileIntradayScene {
  readonly signature: string;
  readonly priceLayer: PriceLayerScene;
  readonly volumeBars: readonly MobileVolumeBar[];
  readonly lastVolume: number;
}

/**
 * 由共享投影计算移动分时场景。竞价无指示价时沿昨收参考轴显示（仅显示层），
 * 更新点只标指示价或可匹配量变化；均价只画可见分钟内的点。
 */
export function buildMobileIntradayScene(projection: MobileIntradayProjection, lastClose: Cents, averagePoints: readonly { readonly time: number; readonly value: number }[]): MobileIntradayScene {
  const close = moneyToChartNumber(lastClose) / 100;
  const auction = auctionDisplayPoints(projection.visibleAuctionPoints, close);
  const visibleTimes = new Set(projection.visiblePoints.map(point => point.time));
  const y = (value: number) => projection.priceY(value);
  const marks = projection.volumeMarks();
  return {
    signature: projection.signature,
    priceLayer: {
      auctionLine: auction.map(point => ({ x: intradayChartX({ phase: "auction", minute: point.time }), y: y(point.value) })),
      auctionUpdates: auction.filter(point => point.updated).map(point => ({ x: intradayChartX({ phase: "auction", minute: point.time }), y: y(point.value) })),
      sessionJoin: auctionContinuousJoin(auction, projection.visiblePoints).map(point => ({ x: point.x, y: y(point.value) })),
      priceLine: projection.visiblePoints.map(point => ({ x: intradayChartX({ phase: "continuous", minute: point.time }), y: y(point.value) })),
      averageLine: averagePoints.filter(point => visibleTimes.has(point.time)).map(point => ({ x: intradayChartX({ phase: "continuous", minute: point.time }), y: y(point.value) })),
    },
    volumeBars: marks.map(mark => ({ x: mark.x, height: mark.height, buy: mark.buy === true })),
    lastVolume: marks.at(-1)?.volume ?? 0,
  };
}
