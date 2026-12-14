import { centsToYuanText } from "../utils/money.ts";
import type { Cents } from "../types/engine.ts";
import { Fragment, useCallback, useMemo, useState } from "react";
import type { MobileIntradayProjection } from "../mobile/market-model.ts";
import { formatSharesAsLots } from "../utils/format.ts";
import type { IndicatorResultState } from "./indicator-results.ts";
import type { PriceChartIndicator } from "./price-chart-runtime.ts";
import { buildIntradayScene, nearestVolumeMark, type SceneVolumeMark } from "./intraday-scene.ts";
import { drawPriceLayer, drawSecondaryLayer } from "./intraday-canvas-renderer.ts";
import { CanvasLayer, type CanvasPaint } from "./CanvasLayer.tsx";
import "./desktop-intraday.css";

interface Props {
  projection: MobileIntradayProjection;
  lastClose: Cents;
  dayRange?: Readonly<{ high: number; low: number; volume?: number }>;
  indicator: PriceChartIndicator;
  result: IndicatorResultState;
  averagePoints?: readonly { time: number; value: number }[];
}
const times = [[0, "09:15"], [16, "09:30"], [37, "10:30"], [58, "11:30/13:00"], [79, "14:00"], [100, "15:00"]] as const;
function Grid() {
  return <><rect x="0" y="0" width="16" height="100" className="intraday-auction-zone" />{[16, 37, 58, 79].map(x => <line key={x} x1={x} x2={x} y1="0" y2="100" className="intraday-gridline" />)}</>;
}
function TimeAxis() {
  return <div className="intraday-time-axis">{times.map(([x, text]) => <span key={x} style={{ left: `${x}%` }}>{text}</span>)}</div>;
}
function volumeText(mark: SceneVolumeMark) {
  return `${mark.phase === "auction" ? "竞价累计量" : "分钟成交量"} ${formatSharesAsLots(mark.volume)}手`;
}

/**
 * 与移动端共享行情投影；价格、量能和指标使用同一全天槽位，不拉伸已发生行情。
 * 静态层（网格、0% 轴、刻度、时间轴）保留 SVG / DOM 供可访问性与布局；
 * 高频变化的折线、竞价点、量柱与指标由 Canvas 按动画帧合并绘制。
 */
export function DesktopIntradayChart({ projection: p, lastClose, dayRange, indicator, result, averagePoints }: Props) {
  const scene = useMemo(() => buildIntradayScene({ projection: p, lastClose, dayRange, indicator, result, averagePoints }), [p, lastClose, dayRange, indicator, result, averagePoints]);
  const priceClass = (value: number) => value > scene.close ? "up" : value < scene.close ? "down" : "";
  const paintPrice = useCallback<CanvasPaint>((ctx, size, palette) => drawPriceLayer(ctx, scene, size, palette), [scene]);
  const paintSecondary = useCallback<CanvasPaint>((ctx, size, palette) => drawSecondaryLayer(ctx, scene.secondary, size, palette), [scene]);
  const [hoverX, setHoverX] = useState<number | null>(null);
  const secondary = scene.secondary;
  const hovered = hoverX === null || secondary.kind !== "volume" ? null : nearestVolumeMark(secondary.marks, hoverX);
  const showSecondary = indicator !== "none" && indicator !== "intradayAverage";
  return <div className="desktop-intraday" data-signature={p.signature}>
    <div className="intraday-caption"><span>分时走势 · 元</span><span>昨收 {centsToYuanText(lastClose)}</span></div>
    <div className="intraday-price-area">
      {scene.rows.map(({ y, value }, index) => <Fragment key={index}><span className={`intraday-price-label ${priceClass(value)}`} style={{ top: `${y}%` }}>{value.toFixed(2)}</span><span className={`intraday-percent-label ${priceClass(value)}`} style={{ top: `${y}%` }}>{((value / scene.close - 1) * 100).toFixed(2)}%</span></Fragment>)}
      <svg className="intraday-price-plot" viewBox="0 0 100 100" preserveAspectRatio="none" role="img" aria-label="全天分时走势，左侧价格，右侧相对昨收涨跌幅">
        {scene.hasAuction && <desc>无指示价时沿昨收0%参考轴显示；粗点表示竞价指示更新，并非已成交</desc>}
        <Grid />
        {scene.rows.map(({ y }) => <line key={y} x1="0" x2="100" y1={y} y2={y} className="intraday-gridline" />)}
        <line x1="0" x2="100" y1="50" y2="50" className="intraday-baseline" />
      </svg>
      <CanvasLayer className="intraday-price-canvas" paint={paintPrice} />
      {scene.empty && <div className="intraday-empty" role="status">等待行情<br /><small>暂无有效指示价，按昨收0%参考轴显示</small></div>}
    </div>
    <TimeAxis />
    {showSecondary && <div className="intraday-secondary">
      <div className="intraday-volume-caption">{secondary.kind === "volume"
        ? <><span>竞价累计量 · 上限 {formatSharesAsLots(secondary.auctionMax)}手</span><span className="intraday-hover-readout" aria-live="off">{hovered === null ? "" : volumeText(hovered)}</span><span>分钟成交量 · 上限 {formatSharesAsLots(secondary.continuousMax)}手</span></>
        : <span>{indicator.toUpperCase()} {secondary.kind === "indicator" ? secondary.lines.map(line => line.name).join(" / ") : ""}</span>}</div>
      <div className="intraday-secondary-area">
        <svg className="intraday-volume-plot" viewBox="0 0 100 100" preserveAspectRatio="none" role="img" aria-label={indicator === "volume" ? "全天量能，与价格时间轴对齐；竞价累计量与分钟成交量分别缩放" : `${indicator.toUpperCase()} 全天指标`}>
          <Grid />
        </svg>
        <CanvasLayer className="intraday-volume-canvas" paint={paintSecondary}
          onPointerMove={secondary.kind === "volume" ? setHoverX : undefined}
          onPointerLeave={secondary.kind === "volume" ? () => setHoverX(null) : undefined} />
      </div>
    </div>}
  </div>;
}
