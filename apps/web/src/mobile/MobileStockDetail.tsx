import type { StockSpec } from "../types/engine.ts";
import { StockMetrics } from "../components/StockMetrics.tsx";
import { compareMoney, subtractMoney } from "../utils/money.ts";
import { useCallback, useEffect, useMemo, useState, type KeyboardEvent, type ReactNode } from "react";
import type { KlinePoint, LiveIntradayMarket, PricePoint } from "../components/PriceChart";
import { CanvasLayer, type CanvasPaint } from "../components/CanvasLayer.tsx";
import { drawMobileVolumeLayer, drawPriceLayer, type PriceLayerWidths } from "../components/intraday-canvas-renderer.ts";
import { FrameSceneCache, frontendIntradayAverage } from "../components/intraday-scene.ts";
import { buildMobileIntradayScene, type MobileIntradayScene } from "./mobile-intraday-scene.ts";
import type { IndicatorCalculator } from "../components/indicator-results.ts";
import { MarketKlinePanel } from "../components/MarketKlinePanel.tsx";
import { ChartPeriodTabs } from "../components/ChartPeriodTabs.tsx";
import { FiveLevelBook } from "../components/FiveLevelBook.tsx";
import { useTradingTimeline } from "../components/TradingTimelineContext.tsx";
import { MarketTradeTape } from "../components/MarketTradeTape.tsx";
import { marketQuoteFacts } from "../components/market-quote-facts.ts";
import type { IndicatorCapabilities, IntradayAverageCurveInput, IntradayAverageResult, PersonalTradeConfirmation } from "../host/engine-host.ts";
import { TradeConfirmationTable } from "../components/TradeConfirmationTable.tsx";
import type { IndicatorDataSource } from "../store/store.ts";
import { resolveIndicatorRoute } from "../components/indicator-source-policy.ts";
import type { MarketSnap, TradeEvent } from "../types/engine";
import { MobileSpeedSelect } from "./MobileSpeedSelect";
import { MobileGameClock } from "./MobileGameClock";
import { MobileRunToggle } from "./MobileRunToggle";
import { formatTradeLots, MobileIntradayProjection, priceChangePercent, type AuctionPoint } from "../market/market-model";
import { MOBILE_INFO_TABS, type MobileChartPeriod, type MobileInfoTab } from "./mobile-ui-state";
import { calendarCandlePeriod, minuteKlinePeriod } from "../components/kline-periods.ts";
import { intradayAverageYuan } from "../market/market-model";
import { formatDecimalCentsAsYuan, yuan } from "../utils/format";
import "./MobileStockDetail.css";

/** 移动分时折线沿用原 SVG 线宽。 */
const MOBILE_LINE_WIDTHS: PriceLayerWidths = { price: 1.15, average: 1 };

const infoTabs = MOBILE_INFO_TABS;

interface Props {
  stock?: StockSpec | undefined;
  code: string;
  name: string;
  market: MarketSnap;
  minutePoints: readonly PricePoint[];
  auctionPoints: readonly AuctionPoint[];
  dailyCandles: readonly KlinePoint[];
  activeDailyCandle?: KlinePoint;
  indicatorCalculator: IndicatorCalculator | null;
  /** 指标数据源（前端算 vs Rust 算）与宿主能力面；策略见 indicator-source-policy，不支持时显式报错不回退。 */
  indicatorDataSource: IndicatorDataSource;
  indicatorCapabilities: IndicatorCapabilities;
  onIndicatorDataSourceChange: (source: IndicatorDataSource) => void;
  /** Rust 分时均价曲线计算入口；引擎查询 API 重建批次接线，缺省时选 Rust 源显式提示未接线。 */
  calculateIntradayAverageCurve?: (input: IntradayAverageCurveInput) => Promise<readonly (IntradayAverageResult | null)[]>;
  /** 实时分时数据源：提供时分时 Canvas 直接读取行情帧通道，同一分钟内的价量变化不依赖 React 渲染。 */
  liveIntraday?: LiveIntradayMarket;
  /** 当前交易日的实时分钟 K 面板。 */
  minuteKlineContent?: ReactNode;
  /** 本人交割单（W3）：表格状态由调用方持有（宿主查询+分页），组件只渲染。 */
  confirmations?: readonly PersonalTradeConfirmation[];
  confirmationLoading?: boolean;
  confirmationError?: string | null;
  confirmationQueried?: boolean;
  onRefreshConfirmations?: () => void;
  onOlderConfirmations?: () => void;
  /** 按日期查询保留历史（W3）；缺省不渲染。 */
  dateDailyHistoryContent?: ReactNode;
  trades: readonly TradeEvent[];
  elapsedMinutes: number;
  totalMinutes: number;
  klineDays: number;
  period: MobileChartPeriod;
  infoTab: MobileInfoTab;
  speed: number;
  measuredSpeed?: string;
  measuredSpeedTitle?: string;
  running: boolean;
  gameDay: number;
  gameTick: number;
  onKlineDaysChange: (days: number) => void;
  onPeriodChange: (period: MobileChartPeriod) => void;
  onInfoTabChange: (tab: MobileInfoTab) => void;
  marketControlsDisabled?: boolean;
  onSpeedChange: (speed: number) => void;
  onPauseToggle: () => void;
  onBack: () => void;
  onPrevious: () => void;
  onNext: () => void;
  companyContent: ReactNode;
  watchlistControl?: ReactNode;
  canSwitchStock?: boolean;
}

function tone(diff: number): "rise" | "fall" | "flat" {
  return diff > 0 ? "rise" : diff < 0 ? "fall" : "flat";
}

function IntradayPanel({ code, market, minutePoints, auctionPoints, trades, activeDailyCandle, elapsedMinutes, totalMinutes, gameDay, gameTick, indicatorDataSource, indicatorCapabilities, calculateIntradayAverageCurve, liveIntraday }: Pick<Props, "code" | "market" | "minutePoints" | "auctionPoints" | "trades" | "activeDailyCandle" | "elapsedMinutes" | "totalMinutes" | "gameDay" | "gameTick" | "indicatorDataSource" | "indicatorCapabilities" | "calculateIntradayAverageCurve" | "liveIntraday">) {
  const timeline = useTradingTimeline();
  // 渲染时也读取行情帧通道的最新序列，使刻度与说明文字和 Canvas 一致。
  const projection = liveIntraday !== undefined ? liveIntraday.readBase().projection : MobileIntradayProjection.fromInputs({ timeline, market, minutePoints, auctionPoints, trades, activeDailyCandle, elapsedMinutes, totalMinutes, gameDay, gameTick });
  const { visiblePoints, visibleAuctionPoints, scale, displayedAverage, progress } = projection;
  const averageRoute = resolveIndicatorRoute(indicatorDataSource, "intradayAverage", indicatorCapabilities);
  const [rustAveragePoints, setRustAveragePoints] = useState<readonly { time: number; value: number }[]>([]);
  const [rustCurrentAverage, setRustCurrentAverage] = useState<number | null>(null);
  const [rustAveragePending, setRustAveragePending] = useState(false);
  const [rustAverageError, setRustAverageError] = useState<string | null>(null);
  const curvePoints = useMemo(() => minutePoints.filter((point) => point.cumulativeTurnoverCents !== undefined && point.cumulativeVolumeShares !== undefined && point.cumulativeTradeCount !== undefined), [minutePoints]);
  const curveSamples = useMemo(() => curvePoints.map((point) => ({ turnoverCents: point.cumulativeTurnoverCents!, volumeShares: point.cumulativeVolumeShares!, tradeCount: point.cumulativeTradeCount! })), [curvePoints]);
  const dailyTurnoverCents = activeDailyCandle?.tradeStats?.turnoverCents;
  const dailyTradeCount = activeDailyCandle?.tradeStats?.tradeCount;
  const volumeShares = activeDailyCandle?.volume;
  const dailySample = useMemo(() => dailyTurnoverCents === undefined || dailyTradeCount === undefined || volumeShares === undefined ? null : { turnoverCents: dailyTurnoverCents, tradeCount: dailyTradeCount, volumeShares }, [dailyTurnoverCents, dailyTradeCount, volumeShares]);
  const curveSamplesWithCurrent = useMemo(() => {
    if (dailySample === null) return curveSamples;
    const lastSample = curveSamples.at(-1);
    return lastSample?.turnoverCents === dailySample.turnoverCents && lastSample.tradeCount === dailySample.tradeCount && lastSample.volumeShares === dailySample.volumeShares
      ? curveSamples
      : [...curveSamples, dailySample];
  }, [curveSamples, dailySample]);
  useEffect(() => {
    let current = true;
    setRustAveragePoints([]);
    setRustCurrentAverage(null);
    setRustAveragePending(false);
    setRustAverageError(null);
    if (averageRoute.kind !== "rust" || dailySample === null || dailySample.volumeShares === 0) return () => { current = false; };
    if (calculateIntradayAverageCurve === undefined) { setRustAverageError("Rust 分时均价曲线计算入口未接线"); return () => { current = false; }; }
    setRustAveragePending(true);
    const currentSample = curveSamplesWithCurrent.at(-1);
    const seriesKey = `${code}:${gameDay}:${minutePoints.length}:${minutePoints.at(-1)?.time ?? "empty"}:${currentSample?.turnoverCents ?? "none"}:${currentSample?.tradeCount ?? -1}:${currentSample?.volumeShares ?? -1}`;
    void calculateIntradayAverageCurve({ seriesKey, samples: curveSamplesWithCurrent }).then((results) => {
      if (!current) return;
      if (results.length !== curveSamplesWithCurrent.length) throw new Error("Rust 分时均价曲线结果长度与请求不一致");
      const values = results.flatMap((result, index) => {
        const sample = curveSamplesWithCurrent[index];
        if (result === null) {
          if (sample.turnoverCents !== "0" || sample.volumeShares !== 0 || sample.tradeCount !== 0) throw new Error("Rust 分时均价曲线对非零成交事实返回无结果");
          return [];
        }
        if (result.turnoverCents !== sample.turnoverCents || result.volumeShares !== sample.volumeShares) throw new Error("Rust 分时均价曲线返回统计与请求不一致");
        const average = intradayAverageYuan(result.turnoverCents, result.volumeShares);
        return average === null ? [] : [{ time: curvePoints[index]?.time ?? null, value: average }];
      });
      setRustAveragePoints(values.flatMap((point) => point.time === null ? [] : [point]));
      setRustCurrentAverage(values.at(-1)?.value ?? null);
      setRustAveragePending(false);
    }).catch((error: unknown) => {
      if (current) {
        setRustAverageError(error instanceof Error ? error.message : String(error));
        setRustAveragePending(false);
      }
    });
    return () => { current = false; };
  }, [averageRoute.kind, calculateIntradayAverageCurve, code, curvePoints, curveSamples, curveSamplesWithCurrent, dailySample, gameDay, minutePoints]);
  const selectedAverage = averageRoute.kind === "frontend" ? displayedAverage : rustCurrentAverage;
  const averageUnavailableReason = averageRoute.kind === "unsupported"
    ? `所选${indicatorDataSource === "rust" ? "Rust" : "前端"}指标源不支持分时均价，未回退到另一数据源。`
    : rustAveragePending ? "Rust 分时均价曲线计算中…"
      : rustAverageError !== null ? `Rust 分时均价计算失败：${rustAverageError}`
        : dailyTurnoverCents === undefined ? "不支持（缺少真实成交额统计）"
          : volumeShares === undefined ? "不支持（缺少真实成交股数）"
            : "暂无成交";
  const latestPoint = visiblePoints.at(-1);
  const averageFor = useCallback((source: MobileIntradayProjection) => averageRoute.kind === "frontend" ? frontendIntradayAverage(source.visiblePoints) : averageRoute.kind === "rust" ? rustAveragePoints : [], [averageRoute.kind, rustAveragePoints]);
  const scene = buildMobileIntradayScene(projection, market.last_close, averageFor(projection));
  const lastClose = market.last_close;
  const cache = useMemo(() => new FrameSceneCache<MobileIntradayScene>(), []);
  const frameScene = useCallback((frameTime: number) => cache.get(frameTime, () => {
    if (liveIntraday === undefined) return buildMobileIntradayScene(projection, lastClose, averageFor(projection));
    const base = liveIntraday.readBase();
    return buildMobileIntradayScene(base.projection, base.lastClose, averageFor(base.projection));
  }), [cache, liveIntraday, projection, lastClose, averageFor]);
  const paintPrice = useCallback<CanvasPaint>((ctx, size, palette, frameTime) => drawPriceLayer(ctx, frameScene(frameTime).priceLayer, size, palette, MOBILE_LINE_WIDTHS), [frameScene]);
  const paintVolume = useCallback<CanvasPaint>((ctx, size, palette, frameTime) => drawMobileVolumeLayer(ctx, frameScene(frameTime).volumeBars, size, palette), [frameScene]);

  return (
    <section
      className="msd-market-composite"
      aria-label="分时、盘口、分时量和逐笔成交"
      data-intraday-count={visiblePoints.length}
      data-intraday-latest-minute={latestPoint?.time ?? -1}
      data-auction-count={visibleAuctionPoints.length}
      data-intraday-signature={projection.signature}
    >
      <div className="msd-intraday-main">
        <div className="msd-chart-meta">
          <span>集合竞价</span><b className="average">均价:{selectedAverage === null ? averageUnavailableReason : selectedAverage.toFixed(2)}</b>
          <span>最新:{yuan(market.last_price)}</span>
        </div>
        <div className="msd-intraday-chart">
          <div className="msd-price-plot">
          <span className="msd-scale msd-scale-top-price">{scale.top.toFixed(2)}</span>
          <span className="msd-scale msd-scale-top-percent">+{scale.topPercent.toFixed(2)}%</span>
          <span className="msd-scale msd-scale-mid">0.00%</span>
          <span className="msd-scale msd-scale-bottom-price">{scale.bottom.toFixed(2)}</span>
          <span className="msd-scale msd-scale-bottom-percent">{scale.bottomPercent.toFixed(2)}%</span>
          <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-label={`日内分时线已完成 ${Math.round(progress * 100)}%`}>
            <rect className="msd-auction-band" x="0" y="0" width="16" height="100" />
            <line className="msd-session-line" x1="16" x2="16" y1="0" y2="100" />
            <line className="msd-session-line" x1="37" x2="37" y1="0" y2="100" />
            <line className="msd-session-line" x1="58" x2="58" y1="0" y2="100" />
            <line className="msd-session-line" x1="79" x2="79" y1="0" y2="100" />
            {scene.priceLayer.auctionLine.length > 0 && <desc>无指示价时沿昨收0%参考轴显示；粗点表示竞价指示更新，并非已成交</desc>}
          </svg>
          <CanvasLayer className="msd-intraday-canvas" paint={paintPrice} subscribe={liveIntraday?.subscribe} />
          </div>
          <div className="msd-time-axis" aria-hidden="true"><span style={{ left: "0%" }}>09:15</span><span className="after-auction" style={{ left: "16%" }}>09:30</span><span style={{ left: "37%" }}>10:30</span><span className="lunch-turn" style={{ left: "58%" }}>11:30/13:00</span><span style={{ left: "79%" }}>14:00</span><span className="market-close">15:00</span></div>
        </div>
      </div>
      <FiveLevelBook code={code} market={market} />
      <div className="msd-minute-volume">
        <div className="msd-volume-meta"><b>分时量（手）⌄</b><span>量:{formatTradeLots(scene.lastVolume)}手</span><small>{projection.clockTime}</small></div>
        <svg
          className="msd-minute-bars"
          aria-label="集合竞价累计量细线及连续竞价一分钟成交量细线"
          data-auction-volume-line-count={visibleAuctionPoints.length}
        >
          {[16, 37, 58, 79].map((position) => <line key={position} className="msd-volume-guide" x1={`${position}%`} x2={`${position}%`} y1="0" y2="100%" />)}
        </svg>
        <CanvasLayer className="msd-minute-canvas" paint={paintVolume} subscribe={liveIntraday?.subscribe} />
      </div>
      <div className="msd-ticks" aria-label="逐笔成交">
        <MarketTradeTape key={code} code={code} market={market} trades={trades} />
      </div>
    </section>
  );
}

function FundsPanel({ activeDailyCandle }: Pick<Props, "activeDailyCandle">) {
  const facts = marketQuoteFacts(activeDailyCandle);
  const { statsUnavailable } = facts;
  return (
    <section className="msd-funds" aria-labelledby="fund-flow-title">
      <div className="msd-fund-title"><h2 id="fund-flow-title">当日累计成交</h2><span>来自引擎权威撮合统计</span></div>
      <div className="msd-fund-grid">
        <div className="msd-fund-summary">
          <div><span>成交额</span><b>{facts.turnoverCents === null ? "--" : `${formatDecimalCentsAsYuan(facts.turnoverCents)}元`}</b></div>
          <div><span>成交量（手）</span><b>{formatTradeLots(facts.volume)}</b></div>
          <div><span>成交笔数</span><b>{facts.tradeCount === null ? "--" : facts.tradeCount}</b></div>
        </div>
        <div className="msd-fund-bars" aria-label={statsUnavailable ? "旧存档缺少当日成交额和成交笔数" : "资金方向暂无数据"}><p>{statsUnavailable ? "当前旧存档只有成交量，没有可对账的成交额和笔数；进入下一交易日后会恢复完整统计。" : "引擎暂未提供主动买卖方向，故不推算或伪造“大单流入/流出”。"}</p></div>
      </div>
    </section>
  );
}

export function MobileStockDetail(props: Props) {
  const { market } = props;
  const diff = subtractMoney(market.last_price, market.last_close);
  const percent = priceChangePercent(market.last_price, market.last_close);
  const facts = marketQuoteFacts(props.activeDailyCandle);
  const { prices } = facts;

  function moveTabFocus(event: KeyboardEvent<HTMLButtonElement>, items: readonly string[]) {
    const buttons = Array.from(event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]') ?? []);
    const current = buttons.indexOf(event.currentTarget);
    let next: number;
    switch (event.key) {
      case "ArrowLeft": next = (current + items.length - 1) % items.length; break;
      case "ArrowRight": next = (current + 1) % items.length; break;
      case "Home": next = 0; break;
      case "End": next = items.length - 1; break;
      default: return;
    }
    event.preventDefault();
    buttons[next]?.focus();
  }

  return (
    <main className="mobile-stock-detail">
      <header className="msd-header">
        <button type="button" className="msd-back" aria-label="返回股票列表" onClick={props.onBack}>‹</button>
        <MobileGameClock day={props.gameDay} tick={props.gameTick} variant="detail" />
        <button type="button" className="msd-stock-switch msd-previous" aria-label="上一只" disabled={props.canSwitchStock === false} onClick={props.onPrevious}>◀</button>
        <div className="msd-security-title"><strong>{props.name}</strong><small>{props.code}</small></div>
        <button type="button" className="msd-stock-switch msd-next" aria-label="下一只" disabled={props.canSwitchStock === false} onClick={props.onNext}>▶</button>
        <MobileRunToggle running={props.running} disabled={props.marketControlsDisabled} onToggle={props.onPauseToggle} variant="detail" />
        <MobileSpeedSelect
          speed={props.speed}
          measuredSpeed={props.measuredSpeed}
          measuredSpeedTitle={props.measuredSpeedTitle}
          disabled={props.marketControlsDisabled}
          onChange={props.onSpeedChange}
        />
      </header>
      <section className="msd-quote" aria-label="股票报价摘要">
        <div className={`msd-last ${tone(compareMoney(diff, "0"))}`}><strong>{yuan(market.last_price)}</strong><span>{compareMoney(diff, "0") >= 0 ? "+" : ""}{yuan(diff)}　{percent >= 0 ? "+" : ""}{percent.toFixed(2)}%</span></div>
        <div className="msd-day-prices">{([["高", prices?.high], ["低", prices?.low], ["开", prices?.open]] as const).map(([label, price]) => <span key={label}>{label} <b className={price === undefined ? "flat" : tone(compareMoney(price, market.last_close))}>{price === undefined ? "--" : yuan(price)}</b></span>)}</div>
        <div className="msd-stock-stats"><span>昨收 <b>{yuan(market.last_close)}</b></span><span>当日成交量 <b>{formatTradeLots(facts.volume)}手</b></span><span>买一 <b className="rise">{market.best_bid ? yuan(market.best_bid) : "--"}</b></span><span>卖一 <b className="fall">{market.best_ask ? yuan(market.best_ask) : "--"}</b></span></div>
      </section>
      <StockMetrics capital={props.stock} price={market.last_price} volume={facts.volume} mobileTurnoverCents={facts.turnoverCents} />
      {props.watchlistControl && <div className="msd-watchlist">{props.watchlistControl}</div>}
      <ChartPeriodTabs period={props.period} onChange={props.onPeriodChange} panelId="mobile-chart-panel" variant="detail" />
      <label>指标数据源<select aria-label="指标数据源" value={props.indicatorDataSource} onChange={(event) => props.onIndicatorDataSourceChange(event.currentTarget.value === "rust" ? "rust" : "frontend")}><option value="frontend">前端</option><option value="rust">Rust</option></select></label>
      <div id="mobile-chart-panel" role="tabpanel" aria-label={`${props.period}图表`}>
        <div hidden={props.period !== "分时"}><IntradayPanel {...props} /></div>
        {minuteKlinePeriod(props.period) !== null ? props.minuteKlineContent : calendarCandlePeriod(props.period) !== null && <MarketKlinePanel code={props.code} key={props.code} dailyCandles={props.dailyCandles} period={props.period} floatShares={props.stock?.float_shares} indicatorCalculator={props.indicatorCalculator} indicatorDataSource={props.indicatorDataSource} indicatorCapabilities={props.indicatorCapabilities} />}
      </div>
      {props.confirmations !== undefined && <TradeConfirmationTable rows={props.confirmations} loading={props.confirmationLoading ?? false} error={props.confirmationError ?? null} hasQueried={props.confirmationQueried ?? false} onRefresh={props.onRefreshConfirmations ?? (() => { throw new Error("交割单刷新入口未接线"); })} onOlder={props.onOlderConfirmations ?? (() => { throw new Error("交割单翻页入口未接线"); })} />}
      {props.dateDailyHistoryContent}
      <div className="msd-info-tabs" role="tablist" aria-label="股票详情信息">
        {infoTabs.map((item) => <button type="button" role="tab" id={`info-${item}`} aria-controls="mobile-info-panel" aria-selected={props.infoTab === item} tabIndex={props.infoTab === item ? 0 : -1} key={item} onKeyDown={(event) => moveTabFocus(event, infoTabs)} onClick={() => props.onInfoTabChange(item)}>{item}</button>)}
      </div>
      <div id="mobile-info-panel" role="tabpanel" aria-labelledby={`info-${props.infoTab}`}>
        {props.infoTab === "资金" ? <FundsPanel activeDailyCandle={props.activeDailyCandle} /> : props.infoTab === "盘口" ? <section className="msd-info-book"><FiveLevelBook code={props.code} market={market} /></section> : props.companyContent}
      </div>
    </main>
  );
}
