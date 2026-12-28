import type { Cents } from "../types/engine.ts";
import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MobileIntradayProjection } from "../market/market-model.ts";
import { formatSharesAsLots } from "../utils/format.ts";
import type { IndicatorResultState } from "../market/indicator-results.ts";
import type { PriceChartIndicator } from "./price-chart-runtime.ts";
import { buildIntradayScene, FrameSceneCache, intradayLabelKey, nearestVolumeMark, type IntradayScene, type IntradaySceneInput, type SceneVolumeMark } from "./intraday-scene.ts";
import { drawPriceLayer, drawSecondaryLayer } from "./intraday-canvas-renderer.ts";
import { CanvasLayer, type CanvasPaint } from "./CanvasLayer.tsx";
import "./desktop-intraday.css";

/** 实时分时数据源：subscribe 在行情帧变化时通知；read 返回最新的场景输入（不经过 React 状态）。 */
export interface LiveIntradaySource {
  readonly subscribe: (listener: () => void) => () => void;
  readonly read: () => IntradaySceneInput;
}

interface StaticProps {
  projection: MobileIntradayProjection;
  lastClose: Cents;
  dayRange?: Readonly<{ high: number; low: number; volume?: number }>;
  indicator: PriceChartIndicator;
  result: IndicatorResultState;
  averagePoints?: readonly { time: number; value: number }[];
  live?: undefined;
}
type Props = StaticProps | { live: LiveIntradaySource };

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
 * 实时模式下 Canvas 直接读取行情帧通道，只有刻度或说明文字变化时才触发 React 渲染。
 */
export const DesktopIntradayChart = memo(function DesktopIntradayChart(props: Props) {
  const live = props.live;
  const staticInput = live === undefined ? props as StaticProps : null;
  const { projection, lastClose, dayRange, indicator, result, averagePoints } = staticInput ?? ({} as Partial<StaticProps>);
  const read = useMemo<() => IntradaySceneInput>(() => {
    if (live !== undefined) return live.read;
    if (projection === undefined || lastClose === undefined || indicator === undefined || result === undefined) throw new Error("静态分时图缺少投影、昨收或指标输入");
    const input: IntradaySceneInput = { projection, lastClose, dayRange, indicator, result, averagePoints };
    return () => input;
  }, [live, projection, lastClose, dayRange, indicator, result, averagePoints]);
  const baseScene = useMemo(() => buildIntradayScene(read()), [read]);
  const [liveScene, setLiveScene] = useState<IntradayScene | null>(null);
  useEffect(() => setLiveScene(null), [read]);
  const labelScene = liveScene ?? baseScene;
  const labelKeyRef = useRef(intradayLabelKey(labelScene));
  labelKeyRef.current = intradayLabelKey(labelScene);
  const latestSceneRef = useRef(baseScene);
  const rootRef = useRef<HTMLDivElement>(null);
  // 数据源变化时换新缓存，避免同一帧沿用旧数据源的场景。
  const cache = useMemo(() => ({ read, scenes: new FrameSceneCache<IntradayScene>() }), [read]);
  const frameScene = useCallback((frameTime: number) => cache.scenes.get(frameTime, () => {
    const scene = buildIntradayScene(cache.read());
    latestSceneRef.current = scene;
    if (rootRef.current !== null) rootRef.current.dataset.signature = scene.signature;
    if (intradayLabelKey(scene) !== labelKeyRef.current) setLiveScene(scene);
    return scene;
  }), [cache]);
  const paintPrice = useCallback<CanvasPaint>((ctx, size, palette, frameTime) => drawPriceLayer(ctx, frameScene(frameTime), size, palette), [frameScene]);
  const paintSecondary = useCallback<CanvasPaint>((ctx, size, palette, frameTime) => drawSecondaryLayer(ctx, frameScene(frameTime).secondary, size, palette), [frameScene]);
  const [hoverX, setHoverX] = useState<number | null>(null);
  const secondary = labelScene.secondary;
  const hoveredSecondary = latestSceneRef.current.secondary;
  const hovered = hoverX === null || hoveredSecondary.kind !== "volume" ? null : nearestVolumeMark(hoveredSecondary.marks, hoverX);
  const priceClass = (value: number) => value > labelScene.close ? "up" : value < labelScene.close ? "down" : "";
  const sceneIndicator = labelScene.indicator;
  const showSecondary = sceneIndicator !== "none" && sceneIndicator !== "intradayAverage";
  const subscribe = live?.subscribe;
  return <div className="desktop-intraday" ref={rootRef} data-signature={labelScene.signature}>
    <div className="intraday-caption"><span>分时走势 · 元{labelScene.iopvLine.length > 0 ? <span style={{ color: "#8b5cf6", marginLeft: 8 }}>━ 参考净值(IOPV)</span> : null}</span><span>昨收 {labelScene.lastCloseText}</span></div>
    <div className="intraday-price-area">
      {labelScene.rows.map(({ y, value }, index) => <Fragment key={index}><span className={`intraday-price-label ${priceClass(value)}`} style={{ top: `${y}%` }}>{value.toFixed(2)}</span><span className={`intraday-percent-label ${priceClass(value)}`} style={{ top: `${y}%` }}>{((value / labelScene.close - 1) * 100).toFixed(2)}%</span></Fragment>)}
      <svg className="intraday-price-plot" viewBox="0 0 100 100" preserveAspectRatio="none" role="img" aria-label="全天分时走势，左侧价格，右侧相对昨收涨跌幅">
        {labelScene.hasAuction && <desc>无指示价时沿昨收0%参考轴显示；粗点表示竞价指示更新，并非已成交</desc>}
        <Grid />
        {labelScene.rows.map(({ y }) => <line key={y} x1="0" x2="100" y1={y} y2={y} className="intraday-gridline" />)}
        <line x1="0" x2="100" y1="50" y2="50" className="intraday-baseline" />
      </svg>
      <CanvasLayer className="intraday-price-canvas" paint={paintPrice} subscribe={subscribe} />
      {labelScene.empty && <div className="intraday-empty" role="status">等待行情<br /><small>暂无有效指示价，按昨收0%参考轴显示</small></div>}
    </div>
    <TimeAxis />
    {showSecondary && <div className="intraday-secondary">
      <div className="intraday-volume-caption">{secondary.kind === "volume"
        ? <><span>竞价累计量 · 上限 {formatSharesAsLots(secondary.auctionMax)}手</span><span className="intraday-hover-readout" aria-live="off">{hovered === null ? "" : volumeText(hovered)}</span><span>分钟成交量 · 上限 {formatSharesAsLots(secondary.continuousMax)}手</span></>
        : <span>{sceneIndicator.toUpperCase()} {secondary.kind === "indicator" ? secondary.lines.map(line => line.name).join(" / ") : ""}</span>}</div>
      <div className="intraday-secondary-area">
        <svg className="intraday-volume-plot" viewBox="0 0 100 100" preserveAspectRatio="none" role="img" aria-label={sceneIndicator === "volume" ? "全天量能，与价格时间轴对齐；竞价累计量与分钟成交量分别缩放" : `${sceneIndicator.toUpperCase()} 全天指标`}>
          <Grid />
        </svg>
        <CanvasLayer className="intraday-volume-canvas" paint={paintSecondary} subscribe={subscribe}
          onPointerMove={secondary.kind === "volume" ? setHoverX : undefined}
          onPointerLeave={secondary.kind === "volume" ? () => setHoverX(null) : undefined} />
      </div>
    </div>}
  </div>;
});
