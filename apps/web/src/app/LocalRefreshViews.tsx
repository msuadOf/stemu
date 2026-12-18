import type { EtfMarketConfig, StockSpec } from "../types/engine.ts";
import { computeEtfPrevCloseHoldingWeightPct } from "../components/etf-holdings.ts";
import { StockMetrics } from "../components/StockMetrics.tsx";
import { latestAnnualNetIncomeYuan } from "../components/stock-metrics.ts";
import type { SecurityBrowser } from "./useSecurityBrowser.ts";
import { sortSecurityCodes, mobileSecuritySort } from "./security-sort-model.ts";
import { filterSecurityCodes, adjacentSecurityCode, securityListEmptyMessage, securityListKeyboardTarget } from "./security-browser-model.ts";
import { SecurityListControls, WatchlistToggle } from "../components/SecurityListControls.tsx";
import { MarketKlinePanel } from "../components/MarketKlinePanel.tsx";
import { ChartPeriodTabs } from "../components/ChartPeriodTabs.tsx";
import { calendarCandlePeriod, minuteKlinePeriod } from "../components/kline-periods.ts";
import { MinuteKlinePanel } from "../components/MinuteKlinePanel.tsx";
import { RetainedHistoryPanel } from "../components/RetainedHistoryPanel.tsx";
import { PersonalTradeHistoryPanel } from "../components/PersonalTradeHistoryPanel.tsx";
import { TradeConfirmationTable } from "../components/TradeConfirmationTable.tsx";
import { MarketQuotePanel } from "../components/MarketQuotePanel.tsx";
import { addMoney, subtractMoney, compareMoney } from "../utils/money.ts";
import { formatCompactZhInteger } from "../utils/format-compact-zh.ts";
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { useSelector } from "react-redux";
import { CompanyPanel } from "../components/company/CompanyPanel.tsx";
import { actualPublicCompanies } from "../components/company/company-catalog.ts";
import { MarketGrid } from "../components/MarketGrid.tsx";
import { PriceChart } from "../components/PriceChart.tsx";
import { STOCK_LIST, STOCK_NAMES, TRADING_MINUTES_PER_DAY } from "../config/defaults.ts";
import { MobileGameClock } from "../mobile/MobileGameClock.tsx";
import { MobileStockDetail } from "../mobile/MobileStockDetail.tsx";
import { marketCodesForView, priceChangePercent, MobileIntradayProjection } from "../mobile/market-model.ts";
import type { MobileChartPeriod, MobileInfoTab } from "../mobile/mobile-ui-state.ts";
import { store, setIndicatorDataSource, selectPlayerAccountId, type RootState } from "../store/store.ts";
import { selectCompany, updateCompanyReading, type CompanyReading } from "../store/company-slice.ts";
import type { DeliveryMode, EngineHost, PersonalTradeConfirmation } from "../host/engine-host.ts";
import { colorClass, formatSharesAsLots, formatCentsAmount, yuan } from "../utils/format.ts";
import { useTradingTimeline } from "../components/TradingTimelineContext.tsx";
import { useMarketRuntimeActions, useMarketRuntimeData, useMarketRuntimeSelection } from "./MarketRuntimeProvider.tsx";
import { portfolioInputEqual, selectPortfolioInput } from "./portfolio-selector.ts";
import { valueHeldPosition } from "./position-valuation.ts";
import { useLiveIntradayMarket } from "./live-intraday-market.ts";

const PLAYER_ACCOUNT_KEY = "0";

function usePortfolio() {
  const { account, heldPrices } = useSelector(selectPortfolioInput, portfolioInputEqual);
  return useMemo(() => {
    const cash = account?.cash ?? "0";
    const availableCash = subtractMoney(cash, account?.reserved_cash ?? "0");
    const positions = !account ? [] : Object.entries(account.positions)
      .filter(([, position]) => position.qty > 0)
      .map(([code, position]) => {
        const currentPrice = heldPrices[code];
        if (currentPrice === undefined) throw new Error(`持仓 ${code} 缺少行情，不能估值`);
        const valuation = valueHeldPosition(position, currentPrice);
        return {
          code,
          qty: position.qty,
          sellableQty: Math.max(0, position.qty - position.t1_locked - (account.reserved_sell_qty[code] ?? 0)),
          ...valuation,
        };
      });
    const totalMarketValue = positions.reduce((sum, position) => addMoney(sum, position.marketValue), "0");
    const totalPnl = positions.reduce((sum, position) => addMoney(sum, position.pnl), "0");
    return { positions, availableCash, totalMarketValue, totalAssets: addMoney(cash, totalMarketValue), totalPnl };
  }, [account, heldPrices]);
}

export function ClockMarker() {
  const generation = useSelector((state: RootState) => state.snapshot.generation);
  const day = useSelector((state: RootState) => state.snapshot.snapshot?.day ?? 0);
  const tick = useSelector((state: RootState) => state.snapshot.snapshot?.tick ?? 0);
  const markerRef = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const root = markerRef.current?.parentElement;
    if (!root) throw new Error("游戏时钟诊断标记必须直接挂载在应用根节点");
    if (generation === null) delete root.dataset.gameGeneration;
    else root.dataset.gameGeneration = generation;
    root.dataset.gameDay = String(day);
    root.dataset.gameTick = String(tick);
  }, [day, generation, tick]);
  return <span ref={markerRef} hidden data-game-generation={generation} data-game-day={day} data-game-tick={tick} />;
}

export function ConnectedMobileGameClock() {
  const day = useSelector((state: RootState) => state.snapshot.snapshot?.day ?? 0);
  const tick = useSelector((state: RootState) => state.snapshot.snapshot?.tick ?? 0);
  return <MobileGameClock day={day} tick={tick} variant="global" />;
}

export function DesktopDayTag() {
  const timeline = useTradingTimeline();
  const day = useSelector((state: RootState) => state.snapshot.snapshot?.day ?? 0);
  const tick = useSelector((state: RootState) => state.snapshot.snapshot?.tick ?? 0);
  return <span className="day-tag" title={timeline.displayNote ?? undefined}>第 {day + 1} 日 <time>{timeline.clock(tick)}</time>{timeline.customized && <small>（时间简化）</small>}</span>;
}

export function DesktopAssets() {
  const { totalAssets, availableCash, totalPnl } = usePortfolio();
  return <div className="assets">
    <div className="asset"><span className="label">总资产</span><span className="value">{formatCentsAmount(totalAssets)}</span><span className="unit">元</span></div>
    <div className="asset"><span className="label">可用资金</span><span className="value">{formatCentsAmount(availableCash)}</span><span className="unit">元</span></div>
    <div className="asset"><span className="label">总盈亏</span><span className={`value ${colorClass(compareMoney(totalPnl, "0"))}`}>{compareMoney(totalPnl, "0") >= 0 ? "+" : ""}{formatCentsAmount(totalPnl)}</span><span className="unit">元</span></div>
  </div>;
}

interface MarketPanelProps { browser: SecurityBrowser; onSelect: (code: string) => void; onOpen?: (code: string) => void; stocks?: readonly StockSpec[] }
export function ConnectedMarketPanel({ onSelect, onOpen, browser, stocks }: MarketPanelProps) {
  const markets = useSelector((state: RootState) => state.snapshot.snapshot?.markets ?? {});
  const account = useSelector((state: RootState) => state.snapshot.snapshot?.accounts[PLAYER_ACCOUNT_KEY] ?? null);
  const chartCode = useMarketRuntimeSelection();
  const { getPriceHistory, getActiveDailyCandles } = useMarketRuntimeActions();
  const heldCodes = useMemo(() => new Set(Object.entries(account?.positions ?? {}).filter(([, position]) => position.qty > 0).map(([code]) => code)), [account]);
  return <MarketGrid browser={browser} stocks={stocks} markets={markets} selectedCode={chartCode} onSelect={onSelect} onOpen={onOpen} heldCodes={heldCodes} priceHistoryByCode={getPriceHistory()} activeDailyCandles={getActiveDailyCandles()} />;
}

export function ConnectedTerminalStockList({ onSelect, browser }: MarketPanelProps) {
  const markets = useSelector((state: RootState) => state.snapshot.snapshot?.markets ?? {});
  const selectedCode = useMarketRuntimeSelection();
  const account = useSelector((state: RootState) => state.snapshot.snapshot?.accounts[PLAYER_ACCOUNT_KEY]);
  const heldCodes = new Set(Object.entries(account?.positions ?? {}).filter(([, position]) => position.qty > 0).map(([code]) => code));
  const codes = sortSecurityCodes(filterSecurityCodes({ codes: marketCodesForView(Object.keys(markets), STOCK_LIST.map(stock => stock.code), "watchlist", heldCodes), names: STOCK_NAMES, favorites: browser.favorites, heldCodes, query: browser.query, view: browser.view }), markets, browser.sortRules);
  return <nav aria-label="个股列表"><SecurityListControls browser={browser} codes={codes} onOpen={onSelect} />
    {codes.length === 0 && <p className="security-list-empty">{securityListEmptyMessage(browser.view, browser.query, browser.ready)}</p>}
    {codes.map(code => {
      const market = markets[code]!;
      const pct = priceChangePercent(market.last_price, market.last_close);
      return <button type="button" key={code} className="terminal-stock-row" data-security-code={code} onKeyDown={event => {
        const target = securityListKeyboardTarget(codes, code, event.key);
        if (target === null) return;
        event.preventDefault();
        onSelect(target);
        Array.from(event.currentTarget.parentElement!.querySelectorAll<HTMLButtonElement>(".terminal-stock-row")).find(button => button.dataset.securityCode === target)?.focus();
      }} aria-current={code === selectedCode ? "true" : undefined} onClick={() => onSelect(code)}><span><strong>{STOCK_NAMES[code] ?? code}</strong><small>{code}</small></span><span className={colorClass(pct)}><strong>{yuan(market.last_price)}</strong><small>{pct >= 0 ? "+" : ""}{pct.toFixed(2)}%</small></span></button>;
    })}
  </nav>;
}

interface ChartPanelProps {
  stock: StockSpec | undefined;
  browser: SecurityBrowser;
  chartPeriod: MobileChartPeriod;
  setChartPeriod: (period: MobileChartPeriod) => void;
  klineDays: number;
  onTrade?: (side: "Buy" | "Sell") => void;
}
export function ConnectedChartPanel({ stock, chartPeriod, setChartPeriod, klineDays, onTrade, browser }: ChartPanelProps) {
  const panelId = useId();
  const timeline = useTradingTimeline();
  const { getActiveDailyCandles, queryChartHistory, queryMarketHistory, queryCurrentMinuteHistory, queryPersonalTradeHistory, queryPersonalTradeConfirmations, calculateIntradayAverageCurve } = useMarketRuntimeActions();
  // W3 查询域：作用域=宿主世代+本人账户（B3 词表）；面板按 scopeKey 丢弃跨世代的迟到响应。
  const tradeScope = useSelector((state: RootState) => `${state.snapshot.generation}:${selectPlayerAccountId(state)}`);
  const currentTradeDate = useSelector((state: RootState) => state.company.civilDate);
  const hasPlayerAccount = useSelector((state: RootState) => selectPlayerAccountId(state) !== null);
  const tradeMarkets = useSelector((state: RootState) => state.snapshot.snapshot?.markets);
  const tradeCodes = Object.keys(tradeMarkets ?? {});
  const [confirmations, setConfirmations] = useState<readonly PersonalTradeConfirmation[]>([]);
  const [confirmationLoading, setConfirmationLoading] = useState(false);
  const [confirmationError, setConfirmationError] = useState<string | null>(null);
  const [confirmationQueried, setConfirmationQueried] = useState(false);
  const queryConfirmationPage = useCallback(async (beforeReceipt: string | null) => {
    const accountId = selectPlayerAccountId(store.getState());
    if (accountId === null) { setConfirmationError("尚未加入市场，无法查询本人交割单"); return; }
    setConfirmationLoading(true);
    setConfirmationError(null);
    try {
      const rows = await queryPersonalTradeConfirmations(beforeReceipt);
      if (selectPlayerAccountId(store.getState()) !== accountId) return;
      setConfirmations(rows);
      setConfirmationQueried(true);
    } catch (error) {
      setConfirmationError(error instanceof Error ? error.message : String(error));
    } finally {
      setConfirmationLoading(false);
    }
  }, [queryPersonalTradeConfirmations]);
  const refreshConfirmations = useCallback(() => { void queryConfirmationPage(null); }, [queryConfirmationPage]);
  const olderConfirmations = useCallback(() => {
    const oldest = confirmations.at(-1);
    if (oldest === undefined) throw new Error("交割单没有可用于分页的receipt");
    void queryConfirmationPage(oldest.receipt_id);
  }, [confirmations, queryConfirmationPage]);
  const chartCode = useMarketRuntimeSelection();
  const minutePeriod = minuteKlinePeriod(chartPeriod);
  const calendarPeriod = calendarCandlePeriod(chartPeriod);
  useEffect(() => {
    if (calendarPeriod !== null) void queryChartHistory(chartCode);
  }, [calendarPeriod, chartCode, klineDays, queryChartHistory]);
  const market = useSelector((state: RootState) => state.snapshot.snapshot?.markets[chartCode]);
  const trades = useSelector((state: RootState) => state.trades.items);
  const indicatorDataSource = useSelector((state: RootState) => state.settings.indicatorDataSource);
  const { chartData, auctionChartData, dailyChartData, indicatorCalculator, indicatorCapabilities, intradayFeed } = useMarketRuntimeData();
  const liveIntraday = useLiveIntradayMarket(intradayFeed, chartCode, timeline, getActiveDailyCandles, { minutePoints: chartData, auctionPoints: auctionChartData });
  const day = useSelector((state: RootState) => state.snapshot.snapshot?.day ?? 0);
  const tick = useSelector((state: RootState) => state.snapshot.snapshot?.tick ?? 0);
  const etfMarketSnap = useSelector((state: RootState) => state.snapshot.snapshot?.etf_market);
  const annualNetIncomeYuan = useSelector((state: RootState) => {
    const listed = actualPublicCompanies(state.company.companyCatalog, state.company.stockCatalog)
      .find((company) => company.stockCode === chartCode);
    if (listed === undefined) return null;
    const cache = Object.hasOwn(state.company.companies, listed.id)
      ? state.company.companies[listed.id]
      : undefined;
    if (cache === undefined) return null;
    const reports = Object.values(cache.reports).sort((a, b) => b.published_date.localeCompare(a.published_date));
    return latestAnnualNetIncomeYuan(reports);
  });
  if (!market) return null;
  const activeEtfMetrics = (() => {
    if (etfMarketSnap === undefined || etfMarketSnap.code !== chartCode) return undefined;
    const latestPointIopv = chartData.at(-1)?.iopv;
    const iopvCents =
      latestPointIopv !== undefined && Number.isFinite(latestPointIopv) && latestPointIopv > 0
        ? Math.round(latestPointIopv * 100)
        : Number(etfMarketSnap.iopv);
    const priceCents = Number(market.last_price);
    const premiumBp =
      iopvCents > 0 ? Math.round(((priceCents - iopvCents) * 10_000) / iopvCents) : etfMarketSnap.premium_bp;
    return {
      iopv: String(iopvCents),
      premium_bp: premiumBp,
      ...(etfMarketSnap.issued_shares !== undefined ? { issued_shares: etfMarketSnap.issued_shares } : {}),
    };
  })();
  const diff = subtractMoney(market.last_price, market.last_close);
  const pct = priceChangePercent(market.last_price, market.last_close);
  const cls = colorClass(compareMoney(diff, "0"));
  // B2 wire 不随当日分钟K下发观察时刻——"形成中"桶以 engine 同口径的墙钟分钟提供。
  const currentMinuteOfDay = timeline.currentMinuteOfDay(tick);
  return <>
    <div className="chart-toolbar"><ChartPeriodTabs period={chartPeriod} onChange={setChartPeriod} panelId={panelId} variant="terminal" /></div>
    <div className="desktop-stock-metrics-bar"><StockMetrics capital={stock} price={market.last_price} volume={getActiveDailyCandles()[chartCode]?.volume ?? 0} annualNetIncomeYuan={annualNetIncomeYuan} etfMarket={activeEtfMetrics} /></div>
    <div className="stock-detail-header"><div className="detail-left"><div className="detail-name">{STOCK_NAMES[chartCode] ?? chartCode}</div><div className="detail-code">{chartCode}</div></div><div className="detail-prices"><span className={`detail-price ${cls}`}>{yuan(market.last_price)}</span><span className={`detail-change ${cls}`}>{compareMoney(diff, "0") >= 0 ? "+" : ""}{yuan(diff)} ({pct >= 0 ? "+" : ""}{pct.toFixed(2)}%)</span></div><label className="indicator-data-source">指标数据源<select aria-label="指标数据源" value={indicatorDataSource} onChange={(event) => store.dispatch(setIndicatorDataSource(event.currentTarget.value === "rust" ? "rust" : "frontend"))}><option value="frontend">前端</option><option value="rust">Rust</option></select></label>{onTrade && <div className="terminal-quote-actions"><WatchlistToggle browser={browser} code={chartCode} /><button type="button" className="terminal-buy" aria-label="买入此股票" onClick={() => onTrade("Buy")}>买入</button><button type="button" className="terminal-sell" aria-label="卖出此股票" onClick={() => onTrade("Sell")}>卖出</button></div>}</div>
    <div className="market-chart-slot" id={panelId} role="tabpanel" aria-label={`${chartPeriod}图表`}>{chartPeriod === "分时" ? <div className="shared-intraday-host"><PriceChart dayRange={getActiveDailyCandles()[chartCode]} intraday={MobileIntradayProjection.fromInputs({ timeline, market, minutePoints: chartData, auctionPoints: auctionChartData, trades: [], elapsedMinutes: chartData.length, totalMinutes: TRADING_MINUTES_PER_DAY, gameDay: day, gameTick: tick })} data={chartData} dailyCandles={dailyChartData} lastClose={market.last_close} chartType="分时" klineDays={klineDays} indicatorCalculator={indicatorCalculator} indicatorDataSource={indicatorDataSource} indicatorCapabilities={indicatorCapabilities} calculateIntradayAverageCurve={calculateIntradayAverageCurve} liveIntraday={liveIntraday} /></div> : calendarPeriod !== null ? <div className="shared-kline-host"><MarketKlinePanel code={chartCode} key={`${chartCode}:${calendarPeriod}`} dailyCandles={dailyChartData} period={calendarPeriod} floatShares={stock?.float_shares} indicatorCalculator={indicatorCalculator} indicatorDataSource={indicatorDataSource} indicatorCapabilities={indicatorCapabilities} /></div> : minutePeriod !== null ? <MinuteKlinePanel key={`${tradeScope}:${chartCode}:${minutePeriod}`} scopeKey={tradeScope} code={chartCode} currentDate={currentTradeDate} queryCurrentMinuteHistory={queryCurrentMinuteHistory} tickRefreshKey={`${day}:${tick}`} currentMinuteOfDay={currentMinuteOfDay} period={minutePeriod} /> : null}</div>
    <div className="order-book">
      <MarketQuotePanel code={chartCode} market={market} candle={getActiveDailyCandles()[chartCode]} trades={trades} />
      <details className="order-book-queries"><summary>历史日K与本人交割单查询</summary><details><summary>按日期查询历史日K</summary><RetainedHistoryPanel key={`${tradeScope}:${chartCode}:dates`} scopeKey={tradeScope} code={chartCode} currentDate={currentTradeDate} query={queryMarketHistory} /></details><TradeConfirmationTable rows={confirmations} loading={confirmationLoading} error={confirmationError} hasQueried={confirmationQueried} onRefresh={refreshConfirmations} onOlder={olderConfirmations} />{hasPlayerAccount ? <PersonalTradeHistoryPanel scopeKey={tradeScope} query={queryPersonalTradeHistory} initialDate={currentTradeDate} codes={tradeCodes} /> : <p className="empty">尚未加入市场，无法查询本人交割历史。</p>}</details>
    </div>
  </>;
}

export function PositionsPanel({ onOpenMarket }: { onOpenMarket: () => void }) {
  const { positions, availableCash, totalMarketValue, totalAssets, totalPnl } = usePortfolio();
  return <><section className="mobile-portfolio-summary" aria-label="账户资产概览"><div className="mobile-assets-total"><span>总资产</span><strong>{formatCentsAmount(totalAssets)}元</strong><small>可用资金 {formatCentsAmount(availableCash)}元</small></div><div><span>持仓市值</span><b>{formatCentsAmount(totalMarketValue)}元</b></div><div><span>浮动盈亏</span><b className={colorClass(compareMoney(totalPnl, "0"))}>{compareMoney(totalPnl, "0") >= 0 ? "+" : ""}{formatCentsAmount(totalPnl)}元</b></div></section><div className="mobile-position-list-head"><strong>我的持仓</strong><span>{positions.length} 只</span></div><div className="mobile-position-table-wrap"><table className="grid-table"><thead><tr><th>代码</th><th className="num">持仓</th><th className="num">可卖</th><th className="num">成本</th><th className="num">市值</th><th className="num">盈亏</th></tr></thead><tbody>
    {positions.length === 0 && <tr><td colSpan={6} className="empty"><div className="mobile-position-empty"><b>暂无持仓</b><span>从行情选择股票，通过“交易”买入后会显示在这里。</span><button type="button" onClick={onOpenMarket}>去看行情</button></div></td></tr>}
    {positions.map((position) => <tr key={position.code}><td className="mono">{position.code} {STOCK_NAMES[position.code]}</td><td className="num">{position.qty}</td><td className="num">{position.sellableQty}</td><td className="num">{yuan(position.avgCost)}</td><td className="num">{formatCentsAmount(position.marketValue)}元</td><td className={`num ${colorClass(compareMoney(position.pnl, "0"))}`}>{compareMoney(position.pnl, "0") >= 0 ? "+" : ""}{formatCentsAmount(position.pnl)}元</td></tr>)}
  </tbody></table></div></>;
}

export function TradesPanel({ code }: { code?: string | undefined }) {
  const timeline = useTradingTimeline();
  const allTrades = useSelector((state: RootState) => state.trades.items);
  const trades = code === undefined ? allTrades : allTrades.filter(trade => trade.code === code);
  const lastCloses = useSelector(
    (state: RootState) => Object.fromEntries(Object.entries(state.snapshot.snapshot?.markets ?? {}).map(([code, market]) => [code, market.last_close])),
    (left, right) => Object.keys(left).length === Object.keys(right).length && Object.entries(left).every(([code, value]) => right[code] === value),
  );
  return <div className="trade-feed"><table className="grid-table">
    <thead><tr><th>序号</th><th>成交时间</th><th>代码</th><th className="num">成交价</th><th className="num">成交量（手）</th></tr></thead>
    <tbody>{trades.length === 0
      ? <tr><td colSpan={5} className="empty">等待成交…</td></tr>
      : trades.map(trade => {
        const diff = subtractMoney(trade.price, lastCloses[trade.code] ?? trade.price);
        return <tr key={trade.seq}>
          <td className="mono">{trade.seq}</td>
          <td className="mono">{timeline.tradeTime(trade.tick)}</td>
          <td className="mono">{trade.code}</td>
          <td className={`num ${colorClass(compareMoney(diff, "0"))}`}>{yuan(trade.price)}</td>
          <td className="num">{formatSharesAsLots(trade.qty)}</td>
        </tr>;
      })}</tbody>
  </table></div>;
}

export interface UserPanelProps { running: boolean; pauseAfterClose: boolean; pauseBeforeOpen: boolean; pausePreferencesPending: boolean; deliveryMode: DeliveryMode | null; deliveryModes: readonly DeliveryMode[]; deliveryLabels: Record<DeliveryMode, string>; onPauseAfterCloseChange: (value: boolean) => void; onPauseBeforeOpenChange: (value: boolean) => void; onDeliveryModeChange: (mode: DeliveryMode) => void; onSave: () => void; loadDisabled?: boolean; onLoad?: (() => void) | undefined; onSaveFile: () => void; onLoadFile: () => void }
export function AccountOverview() {
  const { totalAssets, availableCash, totalPnl } = usePortfolio();
  return <section className="mobile-user-overview" aria-label="我的账户"><span>模拟账户</span><strong>{formatCentsAmount(totalAssets)}元</strong><div><span>可用资金 <b>{formatCentsAmount(availableCash)}元</b></span><span>持仓盈亏 <b className={colorClass(compareMoney(totalPnl, "0"))}>{compareMoney(totalPnl, "0") >= 0 ? "+" : ""}{formatCentsAmount(totalPnl)}元</b></span></div></section>;
}

type GameStateProps = Pick<UserPanelProps, "running" | "pauseAfterClose" | "pauseBeforeOpen" | "pausePreferencesPending" | "deliveryMode" | "deliveryModes" | "deliveryLabels" | "onPauseAfterCloseChange" | "onPauseBeforeOpenChange" | "onDeliveryModeChange">;
/** 运行中生效的宿主控制：自然日暂停偏好与 Publisher 刷新方式。 */
export function GameStateControls(props: GameStateProps) {
  const day = useSelector((state: RootState) => state.snapshot.snapshot?.day ?? 0);
  return <section className="mobile-game-state" aria-label="游戏状态"><div><span>当前进度</span><b>第 {day + 1} 个交易日</b></div><div><span>模拟状态</span><b>{props.running ? "交易中" : "已暂停"}</b></div><label><input type="checkbox" checked={props.pauseAfterClose} disabled={props.pausePreferencesPending} onChange={(event) => props.onPauseAfterCloseChange(event.currentTarget.checked)} />收盘后暂停复盘</label><label><input type="checkbox" checked={props.pauseBeforeOpen} disabled={props.pausePreferencesPending} onChange={(event) => props.onPauseBeforeOpenChange(event.currentTarget.checked)} />开盘前暂停查看资讯</label>{props.deliveryMode !== null && props.deliveryModes.length > 0 && <div><label htmlFor="mobile-delivery-mode">刷新方式</label><select id="mobile-delivery-mode" value={props.deliveryMode} onChange={(event) => props.onDeliveryModeChange(event.target.value as DeliveryMode)}>{props.deliveryModes.map((mode) => <option key={mode} value={mode}>{props.deliveryLabels[mode]}</option>)}</select></div>}</section>;
}

type DataManagementProps = Pick<UserPanelProps, "onSave" | "loadDisabled" | "onLoad" | "onSaveFile" | "onLoadFile">;
export function DataManagement(props: DataManagementProps) {
  const savePolicyId = useId();
  return <div className="mobile-user-section"><h4>数据管理</h4><p id={savePolicyId} className="save-policy-description">完整自然日结束后自动存档，日内不保存；设置的文件仅在后续日终更新。首次日终前没有可读档案。</p><button type="button" aria-describedby={savePolicyId} onClick={props.onSave}>日终存档说明</button>{props.onLoad !== undefined ? <button type="button" onClick={props.onLoad}>读取本地进度</button> : <p>共享市场日终档案由 Server 保存；请在 Server 管理归档，不读取本地快速槽。</p>}<button type="button" aria-describedby={savePolicyId} onClick={props.onSaveFile}>设置日终存档文件</button><button type="button" disabled={props.loadDisabled} onClick={props.onLoadFile}>从文件读取</button></div>;
}

export function ChartAttribution() {
  return <details className="chart-attribution"><summary>关于图表</summary><p>TradingView Lightweight Charts™<br />Copyright (с) 2025 TradingView, Inc. <a href="https://www.tradingview.com/" target="_blank" rel="noreferrer">TradingView</a></p></details>;
}

interface CompanyPanelActions { companySystemEnabled: boolean; initialCivilDate: string; onCompanyQuery: (companyId: string, cursor: string | null) => void; onAdvanceCivilDay: () => Promise<void>; contractReadHost?: EngineHost | null }
interface MobileDetailProps extends CompanyPanelActions { stock: StockSpec | undefined; browser: SecurityBrowser; klineDays: number; setKlineDays: Dispatch<SetStateAction<number>>; period: MobileChartPeriod; infoTab: MobileInfoTab; speed: number; measuredSpeed: string; measuredSpeedTitle: string; running: boolean; marketControlsDisabled?: boolean; onPeriodChange: (period: MobileChartPeriod) => void; onInfoTabChange: (tab: MobileInfoTab) => void; onSpeedChange: (speed: number) => void; onPauseToggle: () => void; onBack: () => void; onSelect: (code: string) => void }

export function ConnectedCompanyPanel(props: CompanyPanelActions & { stockContext?: boolean; etfConfig?: EtfMarketConfig }) {
  const chartCode = useMarketRuntimeSelection();
  const companyState = useSelector((state: RootState) => state.company);
  const etfMarket = useSelector((state: RootState) => state.snapshot.snapshot?.etf_market);
  const snapshotMarkets = useSelector((state: RootState) => state.snapshot.snapshot?.markets);
  const etfLastPrice = props.etfConfig !== undefined ? snapshotMarkets?.[props.etfConfig.etf_code]?.last_price : undefined;
  const membership = useSelector((state: RootState) => state.remoteMembership);
  const snapshotGeneration = useSelector((state: RootState) => state.snapshot.generation);
  const owner = membership.ready === false || membership.needsRejoin || (membership.generation !== undefined && membership.generation !== snapshotGeneration) ? null : membership.accountId;
  // 旧经营模式也有公开报告，但没有本人权益、公司行为和税务查询所需的状态。
  const contractReadContext = useMemo(() => !props.companySystemEnabled ? undefined : ({ host: props.contractReadHost === undefined ? null : props.contractReadHost, owner,
    refreshKey: JSON.stringify([snapshotGeneration, companyState.generation, owner, companyState.civilDate]),
  }), [props.companySystemEnabled, props.contractReadHost, owner, snapshotGeneration, companyState.generation, companyState.civilDate]);
  if (props.etfConfig !== undefined && chartCode === props.etfConfig.etf_code) {
    const iopvText = etfMarket !== undefined ? `${yuan(etfMarket.iopv)} 元` : "--";
    const priceText = etfLastPrice !== undefined ? `${yuan(etfLastPrice)} 元` : "--";
    const premiumText = etfMarket !== undefined
      ? `${etfMarket.premium_bp >= 0 ? "+" : ""}${(etfMarket.premium_bp / 100).toFixed(2)}%`
      : "--";
    const pcfByCode = new Map((etfMarket?.pcf ?? []).map((c) => [c.code, c.shares_per_basket]));
    const prevCloseWeights = computeEtfPrevCloseHoldingWeightPct(etfMarket?.pcf, snapshotMarkets);
    const issuedBaskets =
      etfMarket?.issued_shares !== undefined &&
      etfMarket.basket_unit_shares !== undefined &&
      etfMarket.basket_unit_shares > 0
        ? Math.floor(etfMarket.issued_shares / etfMarket.basket_unit_shares)
        : null;
    return <section className="etf-f10-panel" aria-label="宽基 ETF 基金资料">
      <header className="etf-f10-head">
        <h2>{STOCK_NAMES[props.etfConfig.etf_code] ?? "全市场宽基ETF"}</h2>
        <span className="mono">{props.etfConfig.etf_code} · 交易型开放式指数基金（ETF · 100% 实物篮子托管）</span>
      </header>
      <p className="etf-f10-desc">
        宽基 ETF 每一份流通份额均由托管专户中锁仓的成份股篮子（PCF）100% 实物足额抵押，无独立实体经营财务报表；实时参考净值（IOPV）由后端按 PCF 篮子精确计算，卖出免征印花税（0.01 元最小变动价位与 T+1 交收为本局游戏简化口径）。
      </p>
      <dl className="etf-f10-summary">
        <div><dt>当前市价</dt><dd className="mono">{priceText}</dd></div>
        <div><dt>实时参考净值（IOPV）</dt><dd className="mono" style={{ color: "#8b5cf6" }}>{iopvText}</dd></div>
        <div><dt>当前折溢价</dt><dd className="mono">{premiumText}</dd></div>
        <div><dt>托管已发行份额</dt><dd className="mono">{etfMarket?.issued_shares !== undefined ? formatCompactZhInteger(etfMarket.issued_shares, "份") : "--"}</dd></div>
        <div><dt>标准申赎篮子</dt><dd className="mono">{etfMarket?.basket_unit_shares !== undefined ? formatCompactZhInteger(etfMarket.basket_unit_shares, "份/篮") : "--"}</dd></div>
        <div><dt>累计申购 / 赎回</dt><dd className="mono">{etfMarket?.total_created_baskets !== undefined ? `${etfMarket.total_created_baskets} 申 / ${etfMarket.total_redeemed_baskets ?? 0} 赎` : "--"}</dd></div>
      </dl>
      <h3>申购赎回清单（PCF）与托管专户持仓</h3>
      <table className="grid-table etf-f10-weights">
        <thead><tr><th>代码</th><th>名称</th><th className="num">持仓占比（截至上日收盘）</th><th className="num">每篮子股数 (PCF)</th><th className="num">托管专户锁仓</th></tr></thead>
        <tbody>
          {props.etfConfig.constituents.map((item) => {
            const perBasket = pcfByCode.get(item.code);
            const totalLocked = perBasket !== undefined && issuedBaskets !== null ? perBasket * issuedBaskets : null;
            const prevWeightPct = prevCloseWeights.get(item.code);
            return (
              <tr key={item.code}>
                <td className="mono">{item.code}</td>
                <td>{STOCK_NAMES[item.code] ?? item.code}</td>
                <td className="num mono">{prevWeightPct !== undefined ? `${prevWeightPct.toFixed(2)}%` : "--"}</td>
                <td className="num mono">{perBasket !== undefined ? formatCompactZhInteger(perBasket, "股") : "--"}</td>
                <td className="num mono">{totalLocked !== null ? formatCompactZhInteger(totalLocked, "股") : "--"}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </section>;
  }
  const companies = actualPublicCompanies(companyState.companyCatalog, companyState.stockCatalog);
  const listed = companies.find(company => company.stockCode === chartCode);
  const companyId = props.stockContext ? listed?.id ?? null : companyState.selectedCompanyId ?? listed?.id ?? null;
  const onCompanyChange = (nextCompanyId: string) => {
    store.dispatch(selectCompany(nextCompanyId));
  };
  const onReadingChange = (changes: Partial<CompanyReading>) => {
    if (companyId !== null) store.dispatch(updateCompanyReading({ generation: companyState.generation, companyId, changes }));
  };
  return <CompanyPanel allowCompanySelection={!props.stockContext} companyId={companyId} companyState={companyState} initialCivilDate={props.initialCivilDate} onCompanyChange={onCompanyChange} onReadingChange={onReadingChange} onQuery={props.onCompanyQuery} onAdvanceCivilDay={props.onAdvanceCivilDay} contractReadContext={contractReadContext} />;
}

export function ConnectedMobileDetail(props: MobileDetailProps) {
  const chartCode = useMarketRuntimeSelection();
  const timeline = useTradingTimeline();
  const { queryChartHistory, queryMarketHistory, queryCurrentMinuteHistory, queryPersonalTradeConfirmations, calculateIntradayAverageCurve } = useMarketRuntimeActions();
  // W3 查询域：作用域与桌面 ConnectedChartPanel 同源；移动端复用同批状态机。
  const tradeScope = useSelector((state: RootState) => `${state.snapshot.generation}:${selectPlayerAccountId(state)}`);
  const currentTradeDate = useSelector((state: RootState) => state.company.civilDate);
  const [confirmations, setConfirmations] = useState<readonly PersonalTradeConfirmation[]>([]);
  const [confirmationLoading, setConfirmationLoading] = useState(false);
  const [confirmationError, setConfirmationError] = useState<string | null>(null);
  const [confirmationQueried, setConfirmationQueried] = useState(false);
  const queryConfirmationPage = useCallback(async (beforeReceipt: string | null) => {
    const accountId = selectPlayerAccountId(store.getState());
    if (accountId === null) { setConfirmationError("尚未加入市场，无法查询本人交割单"); return; }
    setConfirmationLoading(true);
    setConfirmationError(null);
    try {
      const rows = await queryPersonalTradeConfirmations(beforeReceipt);
      if (selectPlayerAccountId(store.getState()) !== accountId) return;
      setConfirmations(rows);
      setConfirmationQueried(true);
    } catch (error) {
      setConfirmationError(error instanceof Error ? error.message : String(error));
    } finally {
      setConfirmationLoading(false);
    }
  }, [queryPersonalTradeConfirmations]);
  const refreshConfirmations = useCallback(() => { void queryConfirmationPage(null); }, [queryConfirmationPage]);
  const olderConfirmations = useCallback(() => {
    const oldest = confirmations.at(-1);
    if (oldest === undefined) throw new Error("交割单没有可用于分页的receipt");
    void queryConfirmationPage(oldest.receipt_id);
  }, [confirmations, queryConfirmationPage]);
  useEffect(() => {
    if (calendarCandlePeriod(props.period) !== null) void queryChartHistory(chartCode);
  }, [chartCode, props.klineDays, props.period, queryChartHistory]);
  const { chartData, auctionChartData, dailyChartData, indicatorCalculator, indicatorCapabilities, intradayFeed } = useMarketRuntimeData();
  const { getActiveDailyCandles } = useMarketRuntimeActions();
  const liveIntraday = useLiveIntradayMarket(intradayFeed, chartCode, timeline, getActiveDailyCandles, { minutePoints: chartData, auctionPoints: auctionChartData }, "latest-minute");
  const markets = useSelector((state: RootState) => state.snapshot.snapshot?.markets ?? {});
  const market = markets[chartCode];
  const marketCodes = Object.keys(markets);
  const account = useSelector((state: RootState) => state.snapshot.snapshot?.accounts[PLAYER_ACCOUNT_KEY]);
  const allTrades = useSelector((state: RootState) => state.trades.items);
  const trades = useMemo(() => allTrades.filter((trade) => trade.code === chartCode), [allTrades, chartCode]);
  const day = useSelector((state: RootState) => state.snapshot.snapshot?.day ?? 0);
  const tick = useSelector((state: RootState) => state.snapshot.snapshot?.tick ?? 0);
  const indicatorDataSource = useSelector((state: RootState) => state.settings.indicatorDataSource);
  if (!market) return null;
  const heldCodes = new Set(Object.entries(account?.positions ?? {}).filter(([, position]) => position.qty > 0).map(([code]) => code));
  const orderedCodes = sortSecurityCodes(filterSecurityCodes({ codes: marketCodesForView(marketCodes, STOCK_LIST.map((stock) => stock.code), "watchlist", heldCodes), names: STOCK_NAMES, favorites: props.browser.favorites, heldCodes, query: props.browser.query, view: props.browser.view }), markets, mobileSecuritySort(props.browser.sortRules));
  const previous = adjacentSecurityCode(orderedCodes, chartCode, -1);
  const next = adjacentSecurityCode(orderedCodes, chartCode, 1);
  const latestMinute = chartData.at(-1)?.time;
  const elapsedMinutes = latestMinute === undefined ? 0 : Math.min(TRADING_MINUTES_PER_DAY, Math.floor(latestMinute) + 1);
  // B2 wire 不随当日分钟K下发观察时刻——"形成中"桶以 engine 同口径的墙钟分钟提供。
  const currentMinuteOfDay = timeline.currentMinuteOfDay(tick);
  return <MobileStockDetail stock={props.stock} code={chartCode} name={STOCK_NAMES[chartCode] ?? chartCode} market={market} minutePoints={chartData} auctionPoints={auctionChartData} dailyCandles={dailyChartData} activeDailyCandle={getActiveDailyCandles()[chartCode]} indicatorCalculator={indicatorCalculator} indicatorDataSource={indicatorDataSource} indicatorCapabilities={indicatorCapabilities} onIndicatorDataSourceChange={(source) => store.dispatch(setIndicatorDataSource(source))} calculateIntradayAverageCurve={calculateIntradayAverageCurve} liveIntraday={liveIntraday} confirmations={confirmations} confirmationLoading={confirmationLoading} confirmationError={confirmationError} confirmationQueried={confirmationQueried} onRefreshConfirmations={refreshConfirmations} onOlderConfirmations={olderConfirmations} minuteKlineContent={minuteKlinePeriod(props.period) !== null ? <MinuteKlinePanel key={`${tradeScope}:${chartCode}:${minuteKlinePeriod(props.period)}`} scopeKey={tradeScope} code={chartCode} currentDate={currentTradeDate} queryCurrentMinuteHistory={queryCurrentMinuteHistory} tickRefreshKey={`${day}:${tick}`} currentMinuteOfDay={currentMinuteOfDay} period={minuteKlinePeriod(props.period)!} /> : undefined} dateDailyHistoryContent={<details><summary>按日期查询历史日K</summary><RetainedHistoryPanel key={`${tradeScope}:${chartCode}:dates`} scopeKey={tradeScope} code={chartCode} currentDate={currentTradeDate} query={queryMarketHistory} /></details>} trades={trades} elapsedMinutes={elapsedMinutes} totalMinutes={TRADING_MINUTES_PER_DAY} klineDays={props.klineDays} period={props.period} infoTab={props.infoTab} speed={props.speed} measuredSpeed={props.measuredSpeed} measuredSpeedTitle={props.measuredSpeedTitle} running={props.running} marketControlsDisabled={props.marketControlsDisabled} gameDay={day} gameTick={tick} onKlineDaysChange={props.setKlineDays} onPeriodChange={props.onPeriodChange} onInfoTabChange={props.onInfoTabChange} onSpeedChange={props.onSpeedChange} onPauseToggle={props.onPauseToggle} onBack={props.onBack} canSwitchStock={previous !== null && next !== null} onPrevious={() => { if (previous !== null) props.onSelect(previous); }} onNext={() => { if (next !== null) props.onSelect(next); }} watchlistControl={<WatchlistToggle browser={props.browser} code={chartCode} />} companyContent={<ConnectedCompanyPanel companySystemEnabled={props.companySystemEnabled} initialCivilDate={props.initialCivilDate} onCompanyQuery={props.onCompanyQuery} onAdvanceCivilDay={props.onAdvanceCivilDay} contractReadHost={props.contractReadHost} />} />;
}
