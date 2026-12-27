import { runtimeLog } from "./app/runtime-log.ts";
import { RuntimeDiagnostics } from "./app/RuntimeDiagnostics.tsx";
import { applyBaselineEffects } from "./app/baseline-effects.ts";
/**
 * 应用根组件（WS-4 完整版）。
 *
 * 架构：
 * - WASM 引擎在 Web Worker 中运行（不阻塞 UI）。
 * - 桌面/移动按横竖屏切换布局。
 * - AG Grid 行情表 + Lightweight Charts 分时图（量能/MACD/KDJ）。
 * - 自动单/条件单（客户端侧）。
 * - 亮/暗主题切换。
 */
import { useEffect, useMemo, useRef, useState, useCallback, lazy, Suspense } from "react";
import { Button, Card, HTMLSelect, Switch } from "@blueprintjs/core";
import { useSelector } from "react-redux";
import type { DeliveryMode, EngineHost, SpeedMetrics } from "./host/engine-host";
import type { HostFailure, HostUpdate } from "./host/host-update.ts";
import { isObserverOnlyFailure } from "./host/protocol-failure.ts";
import { CompanyQueryCoordinator } from "./host/company-query-coordinator.ts";
import { ProtocolCoordinator } from "./host/protocol-coordinator.ts";
import { SpeedMetricsRequestGate, speedMetricsMatchesUiState } from "./host/speed";
import { SessionControlCommands } from "./app/session-control-commands.ts";
import { InitialAllocationSummary } from "./components/InitialAllocationSummary.tsx";
import { EtfStabilizationStatus } from "./components/EtfStabilizationStatus.tsx";
import { TICK_GRANULARITY_SPECS, type SimulationTickGranularity } from "./components/etf-stabilization-draft.ts";
import type { SnapshotDayTiming } from "./types/generated/SnapshotDayTiming.ts";
import { MarketMonitorPanel } from "./components/MarketMonitorPanel.tsx";
import { formatTradingFeesSummary } from "./components/trading-fees.ts";
import type { InitialAllocation } from "./host/initial-allocation.ts";
import type { MarketMonitorSnapshot } from "./host/market-monitor.ts";
import { FatalHostError, SpeedMetricsAlert, StartupStatus } from "./app/HostStatusViews.tsx";
import type { DesktopView } from "./app/DesktopTerminal.tsx";
import { WorkspaceGrid } from "./app/WorkspaceGrid.tsx";
import type { SessionSetup } from "./types/engine";
import {
  setRunning,
  setSpeed,
  setTheme,
  setIndicatorDataSource,
  setShowRenderFps,
  setPauseAfterClose,
  setPauseBeforeOpen,
  store,
  removeAutoOrder,
  toggleAutoOrder,
  markTriggered,
  clearTriggeredOrders,
  type RootState,
} from "./store/store";
import type { SessionRestorePolicy } from "./host/session-startup.ts";
import { useSessionHostLifecycle, type SessionHostPlatform } from "./app/useSessionHostLifecycle.ts";
import { useSaveCommands } from "./app/useSaveCommands.ts";
import { useTradingCommands } from "./app/useTradingCommands.ts";
import { useSpeedMetricsPolling } from "./app/useSpeedMetricsPolling.ts";
import { useSecurityBrowser } from "./app/useSecurityBrowser.ts";
import type { MobilePrimaryTab } from "./mobile/mobile-ui-state";
import { usePausePreferences } from "./app/usePausePreferences.ts";
import { AppRoot, type AppRootShellProps, type StartupSelectionPort } from "./app/AppRoot.tsx";
import { ReturnToStartupControl } from "./app/ReturnToStartupControl.tsx";
import { malformedProtocolFixture, TRADING_E2E_MODE } from "./host/runtime-mode.ts";
import "./App.css";
import "./app/desktop-terminal.css";
import "./app/terminal-theme.css";
import "ag-grid-community/styles/ag-grid.css";
import "ag-grid-community/styles/ag-theme-alpine.css";
import { AUTO_ORDER_LABELS, type AutoOrderType } from "./components/auto-order-manager";
import { useOrientation } from "./hooks/useOrientation";
import type { createSaveFileCommands, DayEndFileTarget } from "./save/save-file";
import type { KeyValueStorage } from "./config/watchlist-preferences.ts";
import type { CredentialStore } from "./auth/credential-store.ts";
import type { StrictSaveEnvelope } from "./save/schema/root.ts";
import { validateDayEndArchive, validateDayEndCandidate, type DayEndSaveReference } from "./save/day-end-candidate.ts";
import { readQuickArchive } from "./save/quick-archive-read.ts";
import { parseSaveSlot } from "./save/save-schema.ts";
import { SessionReplacementGate } from "./save/session-replacement.ts";
import { PlayerOrderRefreshGate, playerOrderFactsRequireRefresh } from "./components/player-orders.ts";
import { MobileSpeedSelect } from "./mobile/MobileSpeedSelect";
import { MobileRunToggle } from "./mobile/MobileRunToggle";
import { MOBILE_PRIMARY_NAV, formatMeasuredSpeed, mobilePrimaryTitle } from "./mobile/mobile-ui-state";
import { yuan } from "./utils/format";
import { QuickTrading } from "./app/quick-trading.ts";
import { splitObservation } from "./app/split-observation.ts";
import { QuickTradingPanel } from "./app/QuickTradingPanel.tsx";
import { QuickTradingContext } from "./app/QuickTradingContext.ts";
import { useMobileUiController } from "./app/useMobileUiController";
import { MobileDetailLayer } from "./mobile/MobileDetailLayer.tsx";
import { MarketRuntimeProvider, useMarketRuntimeActions, useMarketRuntimeSelection } from "./app/MarketRuntimeProvider.tsx";
import {
  ClockMarker,
  ConnectedChartPanel,
  ConnectedCompanyPanel,
  ConnectedMarketPanel,
  ConnectedTerminalStockList,
  ConnectedMobileDetail,
  ConnectedMobileGameClock,
  DesktopAssets,
  DesktopDayTag,
  PositionsPanel,
  TradesPanel,
  type UserPanelProps,
} from "./app/LocalRefreshViews.tsx";
import { SettingsCenter } from "./app/SettingsCenter.tsx";
import { reportFrequencyDraftOf } from "./app/new-game-setup.ts";
import { companyDraftOf, sanitizeCompanyDraft, type CompanyNewGameDraft } from "./config/company-default-preset.ts";
import { undeclaredNewGameFeatures } from "./host/new-game-features.ts";
import type { ReportFrequencyDraft } from "./components/report-frequency.ts";
import { RenderFpsReadout } from "./ui/RenderFpsReadout.tsx";

const PLAYER_ACCOUNT_KEY = "0";
const DevNpcInspector = import.meta.env.DEV ? lazy(() => import("./dev/NpcDecisionInspector.tsx").then((module) => ({ default: module.NpcDecisionInspector }))) : null;
const MAX_DAILY_CANDLES = 360;
const DELIVERY_MODE_LABELS: Record<DeliveryMode, string> = {
  push: "服务端推送 60Hz",
  pull: "客户端拉取 60Hz",
};

declare global {
  interface Window {
    __STOCK_GAME_E2E__?: {
      pause(): Promise<void>;
      advanceToTick(target: number): Promise<number>;
      exportDayEnd(): Promise<unknown>;
      snapshot(): ReturnType<EngineHost["snapshot"]>;
    };
  }
}

interface PersistencePorts {
  saveFiles: ReturnType<typeof createSaveFileCommands>;
  createCredentialStore(): CredentialStore;
  readLegacy(): Promise<StrictSaveEnvelope | null>;
  watchlistStorage(): KeyValueStorage;
  pauseStorage(): KeyValueStorage | null;
}

type AppStartup = StartupSelectionPort & SessionHostPlatform & {
  restorePolicy(target: AppRootShellProps["startupTarget"]): SessionRestorePolicy;
  startupArchiveReader(target: AppRootShellProps["startupTarget"]): (() => Promise<unknown>) | undefined;
};
type AppShellProps = AppRootShellProps & { persistence: PersistencePorts; startup: AppStartup };

export { ReturnToStartupControl };

function AppShell({ preSimulationDays = 0, startupTarget, initialSaveSourceRef, dayEndPersistenceRef, sessionSetup, setSessionSetup, returningToStartup, returningToStartupRef, startupReturnError, onSpawnFailure, onSelectHost, autoOrderMgrRef, hostRef, notice, setNotice, persistence, startup }: AppShellProps) {
  const { loadFromFile, selectDayEndFileTarget } = persistence.saveFiles;
  const canControlMarket = startupTarget.kind !== "remote" || startupTarget.market?.context.can_control === true;
  const hasSnapshot = useSelector((s: RootState) => s.snapshot.snapshot !== null);
  const snapshotGeneration = useSelector((state: RootState) => state.snapshot.generation);
  const currentTradingDay = useSelector((state: RootState) => state.snapshot.snapshot?.day ?? null);
  const readPlayerAccount = () => store.getState().snapshot.snapshot?.accounts[PLAYER_ACCOUNT_KEY] ?? null;
  const speed = useSelector((s: RootState) => s.settings.speed);
  const running = useSelector((s: RootState) => s.settings.running);
  const theme = useSelector((s: RootState) => s.settings.theme);
  const indicatorDataSource = useSelector((s: RootState) => s.settings.indicatorDataSource);
  const showRenderFps = useSelector((s: RootState) => s.settings.showRenderFps);
  const pauseAfterClose = useSelector((s: RootState) => s.settings.pauseAfterClose);
  const pauseBeforeOpen = useSelector((s: RootState) => s.settings.pauseBeforeOpen);
  const autoOrders = useSelector((s: RootState) => s.autoOrders.items);
  const orientation = useOrientation();
  const [startedAt] = useState(() => performance.now());
  const [startupLog, setStartupLog] = useState<{ message: string; line: string }[]>([]);
  const setStartupProgress = useCallback((message: string) => {
    const line = Math.round(performance.now() - startedAt) + " ms · " + message;
    console.info("[游戏启动]", line);
    runtimeLog?.record(line);
    setStartupLog(log => [...log, { message, line }]);
  }, [startedAt]);
  const [ready, setReady] = useState(false);
  const [initializationCommitting, setInitializationCommitting] = useState(false);
  useEffect(() => {
    if (ready) runtimeLog?.record(running ? "行情运行" : "行情暂停");
  }, [ready, running]);
  const [hostBaselineReady, setHostBaselineReady] = useState(false);
  const [showNpcInspector, setShowNpcInspector] = useState(false);
  const [error, setError] = useState<string | HostFailure | null>(null);
  const [activeSetup, setActiveSetup] = useState<SessionSetup>(sessionSetup);
  const [pendingNextDayGranularity, setPendingNextDayGranularity] = useState<SimulationTickGranularity | null>(null);
  const [schedulingTickTiming, setSchedulingTickTiming] = useState(false);
  const [startDateDraft, setStartDateDraft] = useState(sessionSetup.start_date);
  const [floatAllocationDraft, setFloatAllocationDraft] = useState(sessionSetup.float_allocation);
  const [reportFrequencyDraft, setReportFrequencyDraft] = useState<ReportFrequencyDraft>(() => reportFrequencyDraftOf(sessionSetup));
  const [companyDraft, setCompanyDraft] = useState<CompanyNewGameDraft>(() => companyDraftOf(sessionSetup));
  const [initialAllocation, setInitialAllocation] = useState<InitialAllocation | null>(null);
  const [marketMonitor, setMarketMonitor] = useState<MarketMonitorSnapshot | null>(null);
  const [marketMonitorLoading, setMarketMonitorLoading] = useState(false);
  const [marketMonitorError, setMarketMonitorError] = useState<string | null>(null);
  const refreshMarketMonitor = useCallback(() => {
    const query = hostRef.current?.marketMonitor;
    if (query === undefined) {
      setMarketMonitorError("当前宿主不支持市场监控查询");
      return;
    }
    setMarketMonitorLoading(true);
    setMarketMonitorError(null);
    void query()
      .then((snapshot) => {
        setMarketMonitor(snapshot);
      })
      .catch((monitorFailure: unknown) => {
        setMarketMonitorError(monitorFailure instanceof Error ? monitorFailure.message : String(monitorFailure));
      })
      .finally(() => {
        setMarketMonitorLoading(false);
      });
  }, [hostRef]);
  useEffect(() => {
    if (!hostBaselineReady) return;
    refreshMarketMonitor();
  }, [hostBaselineReady, snapshotGeneration, currentTradingDay, refreshMarketMonitor]);
  const [, setStartDateError] = useState<string | null>(null);
  const [speedMetrics, setSpeedMetrics] = useState<SpeedMetrics | null>(null);
  const [speedMetricsError, setSpeedMetricsError] = useState<string | null>(null);
  const [speedMetricsPollingGeneration, setSpeedMetricsPollingGeneration] = useState(0);
  const [deliveryMode, setDeliveryModeState] = useState<DeliveryMode | null>(null);
  const [deliveryModes, setDeliveryModes] = useState<readonly DeliveryMode[]>([]);
  const [pausePreferencesReady, setPausePreferencesReady] = useState(false);
  const speedMetricsRequestGateRef = useRef(new SpeedMetricsRequestGate());
  const speedMetricsLoadInProgressRef = useRef(false);
  const playerOrderRefreshGateRef = useRef(new PlayerOrderRefreshGate());
  const pausePreferencesRef = useRef({ pauseAfterClose, pauseBeforeOpen });
  pausePreferencesRef.current = { pauseAfterClose, pauseBeforeOpen };
  const activeSetupRef = useRef(activeSetup);
  activeSetupRef.current = activeSetup;
  // 读档或新局生效后，新游戏草稿的财报频率与当前局对齐（与其它新局草稿的同步口径一致）。
  useEffect(() => { setReportFrequencyDraft(reportFrequencyDraftOf(activeSetup)); setCompanyDraft(companyDraftOf(activeSetup)); }, [activeSetup]);
  // 新局功能以宿主初始化时的声明为准；宿主未声明时禁用全部高级选项（默认新局不受影响）。
  const declaredNewGameFeatures = ready ? hostRef.current?.capabilities.newGameFeatures : undefined;
  const newGameFeatures = useMemo(() => declaredNewGameFeatures ?? undeclaredNewGameFeatures("当前宿主未声明新局功能支持（宿主或 WASM bindings 版本较旧）"), [declaredNewGameFeatures]);
  useEffect(() => {
    if (declaredNewGameFeatures !== undefined) setCompanyDraft(draft => sanitizeCompanyDraft(draft, declaredNewGameFeatures));
  }, [declaredNewGameFeatures, activeSetup]);
  const [quickTrading] = useState(() => new QuickTrading({ setup: () => activeSetupRef.current, snapshot: () => store.getState().snapshot.snapshot, autoAllowed: () => store.getState().settings.running || TRADING_E2E_MODE, submit: async (intent) => { const host = hostRef.current; if (!host) throw new Error("游戏引擎尚未就绪"); await host.submitIntent(intent); } }));
  const stopStartupRef = useRef<() => Promise<void>>(async () => {});
  const dayEndFileTargetRef = useRef<DayEndFileTarget | null>(null);
  const saveSelectionGenerationRef = useRef(0);
  const sessionReplacementGateRef = useRef(new SessionReplacementGate());
  const pendingSessionNoticeRef = useRef<string | null>(null);
  const companyCoordinatorRef = useRef<CompanyQueryCoordinator | null>(null);
  const protocolCoordinatorRef = useRef<ProtocolCoordinator | null>(null);
  const fatalHostErrorRef = useRef<(failure: string | HostFailure) => void>(() => {});
  fatalHostErrorRef.current = (failure) => {
    if (typeof failure !== "string" && isObserverOnlyFailure(failure)) {
      setNotice(`行情观察未同步：${failure.message}。市场推进未因此暂停。`);
      return;
    }
    store.dispatch(setRunning(false));
    setError(failure);
  };
  const chartCode = useMarketRuntimeSelection();
  const chartStock = activeSetup.stocks.find(stock => stock.code === chartCode);
  const {
    mobileUi,
    dispatchMobileUi,
    mobileTab,
    tradeSheetOpen,
    mobileDetail,
    tradeSheetRef,
    switchMobileTab: switchPrimaryTab,
    openTradeSheet,
    closeTradeSheet,
    showDetailInfo,
    openDetail,
  } = useMobileUiController(orientation, chartCode);
  const { acceptReduction, installBaseline, selectChart, resetMarketHistory, refreshDailyChart, setIndicatorCalculator, configureMarketTiming, hotSwitchMarketTiming } = useMarketRuntimeActions();
  const acceptReductionRef = useRef(acceptReduction);
  acceptReductionRef.current = acceptReduction;
  const installBaselineRef = useRef(installBaseline);
  installBaselineRef.current = installBaseline;
  const hostUpdateRef = useRef<(update: HostUpdate) => void | boolean>(() => false);
  hostUpdateRef.current = (update) => {
    const coordinator = protocolCoordinatorRef.current;
    return coordinator === null ? false : coordinator.accept(update);
  };
  const runningRef = useRef(running);
  runningRef.current = running;
  const [sessionControls] = useState(() => new SessionControlCommands({ hostRef, runningRef,
    onUpdate: (update) => hostUpdateRef.current(update),
    onFatal: (failure) => fatalHostErrorRef.current(failure),
    onRunning: (value) => { runningRef.current = value; store.dispatch(setRunning(value)); },
    onSpeed: (value) => { store.dispatch(setSpeed(value)); setSpeedMetrics(null); setSpeedMetricsError(null); },
    onError: setError,
  }));
  const [desktopView, setDesktopView] = useState<DesktopView>("quotes");
  const [desktopTradingOpen, setDesktopTradingOpen] = useState(false);
  const [desktopTradeSide, setDesktopTradeSide] = useState<"Buy" | "Sell">("Buy");
  const desktopTradeTriggerRef = useRef<HTMLElement | null>(null);
  const changeDesktopTradingOpen = (open: boolean) => {
    if (open && document.activeElement instanceof HTMLElement && !document.activeElement.closest("#section-order")) desktopTradeTriggerRef.current = document.activeElement;
    setDesktopTradingOpen(open);
    const trigger = desktopTradeTriggerRef.current;
    if (!open && trigger?.isConnected && trigger.getClientRects().length > 0) trigger.focus();
  };
  const openDesktopTrade = (side: "Buy" | "Sell" = "Buy") => {
    if (tradeCode !== chartCode || priceText.length === 0) {
      setTradeCode(chartCode);
      const market = store.getState().snapshot.snapshot?.markets[chartCode];
      if (market) setPriceText(yuan(market.last_price));
    }
    setDesktopTradeSide(side);
    changeDesktopTradingOpen(true);
  };
  useEffect(() => {
    if (desktopTradingOpen && orientation === "landscape") tradeSheetRef.current?.querySelector<HTMLInputElement>(`.trade-ticket[data-side="${desktopTradeSide}"] input:not(:disabled)`)?.focus();
  }, [desktopTradingOpen, desktopTradeSide, orientation, tradeSheetRef]);
  const securityBrowser = useSecurityBrowser(setNotice, persistence.watchlistStorage);
  function switchMobileTab(tab: MobilePrimaryTab) {
    if (tab === "market" || tab === "watchlist") securityBrowser.setView(tab === "market" ? "all" : "watchlist");
    switchPrimaryTab(tab);
  }
  const chartPeriod = mobileUi.chartPeriod;
  const [klineDays, setKlineDays] = useState<number>(MAX_DAILY_CANDLES);

  function selectStock(code: string) {
    selectChart(code);
    if (tradeCode !== code || priceText.length === 0) {
      setTradeCode(code);
      const market = store.getState().snapshot.snapshot?.markets[code];
      if (market) setPriceText(yuan(market.last_price));
    }
    if (orientation === "portrait") openDetail(code);
  }

  const protocolPlayerOrders = useSelector((state: RootState) => state.snapshot.playerWorkingOrders);
  const playerOrdersReady = useSelector((state: RootState) => state.snapshot.playerOrdersReady);
  const tradingCommands = useTradingCommands({ hostRef, playerOrderRefreshGateRef, autoOrderMgrRef, activeSetup, readPlayerAccount, protocolPlayerOrders, playerOrdersReady, setNotice });
  const { tradeCode, priceText, autoType, autoTrigger, autoQty } = tradingCommands.form;
  const { autoFieldErrors } = tradingCommands;
  const { setTradeCode, setPriceText, setAutoType, setAutoTrigger, setAutoQty,
    playerOrders, cancelingOrderIds, clearPlayerOrders, clearCancelingOrderIds, cancelPlayerOrder, addAuto, refreshPlayerOrders } = tradingCommands;

  const [cancelAllPending, setCancelAllPending] = useState(false);
  const cancelAllSweepRef = useRef<{ armed: boolean; generation: number }>({ armed: false, generation: 0 });
  async function cancelAllOrders() {
    if (cancelAllPending) return;
    setCancelAllPending(true);
    try {
      const host = hostRef.current;
      if (!host) throw new Error("游戏引擎尚未就绪");
      const generation = saveSelectionGenerationRef.current;
      const hadQueued = quickTrading.pendingReservations().count > 0;
      const orders = await host.playerWorkingOrders();
      if (host !== hostRef.current || generation !== saveSelectionGenerationRef.current) throw new Error("游戏会话已发生变化，请重新核对挂单后撤单");
      await quickTrading.cancelAll(orders);
      quickTrading.clearPendingReservations();
      if (hadQueued) {
        // 同拍已入队、尚未进入订单簿的委托会在下一拍落地为新挂单；武装一次性自动补撤，防止关自动+撤单后多出残留挂单。
        cancelAllSweepRef.current = { armed: true, generation };
      }
      const sweepHint = hadQueued ? "；已同步追踪同拍在途委托并在受理时自动补撤" : "";
      setNotice((orders.length ? `已提交全部 ${orders.length} 笔挂单的撤单请求；自动保持开启` : "暂无活动挂单；自动保持开启") + sweepHint);
    } catch (error) { setNotice(`取消所有失败：${error instanceof Error ? error.message : String(error)}`); }
    finally { setCancelAllPending(false); }
  }

  // 仅本地会话允许读取浏览器快速槽；共享市场的日终档由 Server 管理。
  const getQuickArchive = () => ({
    load: () => {
      if (startupTarget.kind === "remote") throw new Error("共享市场不能读取浏览器快速槽");
      const host = hostRef.current;
      return readQuickArchive({
        fence: host?.waitCheckpointIdle?.bind(host),
        readAuthority: host === null ? startup.startupArchiveReader(startupTarget) : host.readQuickArchive?.bind(host),
        readLegacy: persistence.readLegacy,
        validate: (slot) => validateDayEndArchive(parseSaveSlot(slot)),
      });
    },
  });

  const dayTimingUnsubRef = useRef<(() => void) | null>(null);
  function connectProtocol(host: EngineHost) {
    dayTimingUnsubRef.current?.();
    dayTimingUnsubRef.current = host.onDayTimingChanged?.((timing) => {
      setPendingNextDayGranularity(
        timing.pending_next_day
          ? (timing.pending_next_day.ticks_per_day <= 300 ? "1m" : timing.pending_next_day.ticks_per_day <= 2000 ? "10s" : "1s")
          : null,
      );
      if (
        timing.ticks_per_day !== activeSetupRef.current.ticks_per_day
        || timing.auction_ticks !== activeSetupRef.current.auction_ticks
        || timing.closing_auction_ticks !== activeSetupRef.current.closing_auction_ticks
      ) {
        const updatedSetup: SessionSetup = {
          ...activeSetupRef.current,
          ticks_per_day: timing.ticks_per_day,
          auction_ticks: timing.auction_ticks,
          closing_auction_ticks: timing.closing_auction_ticks,
        };
        activeSetupRef.current = updatedSetup;
        setActiveSetup(updatedSetup);
        const label = timing.ticks_per_day <= 300 ? "1分/t" : timing.ticks_per_day <= 2000 ? "10秒/t" : "1秒/t";
        setNotice(`已热切换为 ${label}（当日分时图已连续保留）`);
      }
      hotSwitchMarketTiming({
        ticks_per_day: timing.ticks_per_day,
        auction_ticks: timing.auction_ticks,
        closing_auction_ticks: timing.closing_auction_ticks,
        day_start_tick: timing.day_start_tick,
      });
    }) ?? null;
    let checkpointGeneration: string | null = null;
    let lastWrittenCheckpoint = -1;
    let pendingCheckpoints = new Set<number>();

    function mirrorAuthorizedCheckpoint(generation: string, reference: DayEndSaveReference) {
      const target = dayEndFileTargetRef.current;
      const pending = pendingCheckpoints;
      if (target === null || checkpointGeneration !== generation || reference.seq <= lastWrittenCheckpoint
        || Array.from(pending).some(seq => seq >= reference.seq)) {
        return;
      }
      pending.add(reference.seq);
      const candidate = host.save(reference).then((slot) => validateDayEndCandidate(slot, reference));
      void dayEndPersistenceRef.current.completed(
        generation,
        candidate,
        (slot, isCurrent) => target.write(slot, () => isCurrent() && target === dayEndFileTargetRef.current),
      ).then((saved) => {
        if (saved && checkpointGeneration === generation) lastWrittenCheckpoint = Math.max(lastWrittenCheckpoint, reference.seq);
        if (saved && host === hostRef.current) setNotice("已更新日终存档的授权文件副本");
      }, (saveError: unknown) => {
        if (host === hostRef.current) setNotice(`日终存档的授权文件副本更新失败：${saveError instanceof Error ? saveError.message : String(saveError)}`);
      }).finally(() => { pending.delete(reference.seq); });
    }
    companyCoordinatorRef.current = new CompanyQueryCoordinator(host, store.dispatch);
    protocolCoordinatorRef.current = new ProtocolCoordinator({
      prepareBaseline(protocolState, baseline, companyGeneration) {
        const company = companyCoordinatorRef.current;
        if (company === null) throw new Error("公司协调器尚未准备 baseline");
        return company.prepareBaseline({ civilDate: baseline.civilDate, revision: baseline.revision, seq: protocolState.snapshot.seq, catalogResolver: baseline.catalogResolver }, companyGeneration);
      },
      onBaseline(protocolState, baseline) {
        const syncDayTiming = (timing: SnapshotDayTiming | undefined) => {
          if (timing === undefined) return;
          setPendingNextDayGranularity(
            timing.pending_next_day
              ? (timing.pending_next_day.ticks_per_day <= 300 ? "1m" : timing.pending_next_day.ticks_per_day <= 2000 ? "10s" : "1s")
              : null,
          );
          if (
            timing.ticks_per_day !== activeSetupRef.current.ticks_per_day
            || timing.auction_ticks !== activeSetupRef.current.auction_ticks
            || timing.closing_auction_ticks !== activeSetupRef.current.closing_auction_ticks
          ) {
            const updatedSetup: SessionSetup = {
              ...activeSetupRef.current,
              ticks_per_day: timing.ticks_per_day,
              auction_ticks: timing.auction_ticks,
              closing_auction_ticks: timing.closing_auction_ticks,
            };
            activeSetupRef.current = updatedSetup;
            setActiveSetup(updatedSetup);
          }
          configureMarketTiming({
            ticks_per_day: timing.ticks_per_day,
            auction_ticks: timing.auction_ticks,
            closing_auction_ticks: timing.closing_auction_ticks,
            day_start_tick: timing.day_start_tick,
          });
        };
        syncDayTiming(protocolState.snapshot.day_timing);
        runtimeLog?.market(protocolState.snapshot, "baseline", activeSetupRef.current);
        const resync = checkpointGeneration === baseline.generation && baseline.continuation !== true;
        applyBaselineEffects(baseline.continuation === true, {
          replaceSession() {
            if (!resync) {
              if (quickTrading.jobs().some(job => job.enabled) || quickTrading.splitJobs().some(job => job.status === "running" || job.status === "paused")) setNotice("已切换游戏会话，定时自动下单与拆单任务已停止，请核对后重新开启");
              quickTrading.reset();
              cancelAllSweepRef.current = { armed: false, generation: 0 };
            } else {
              // 同一局内日终/基线重同步不关闭自动下单开关，仅清理过期本地预占。
              quickTrading.clearPendingReservations();
            }
            saveSelectionGenerationRef.current += 1;
            if (checkpointGeneration !== baseline.generation) {
              checkpointGeneration = baseline.generation;
              lastWrittenCheckpoint = -1;
              pendingCheckpoints = new Set();
              dayEndPersistenceRef.current.install(baseline.generation);
            }
            clearPlayerOrders();
          },
          installView() { installBaselineRef.current(protocolState); setHostBaselineReady(true); },
          refreshOrders() { if (!TRADING_E2E_MODE) void refreshPlayerOrders(); },
        });
        // 观察流补基线时可能跨过日界；如有授权文件，只从权威候选补文件副本，不负责快槽写入。
        if (resync && baseline.latestCheckpoint !== undefined) {
          mirrorAuthorizedCheckpoint(baseline.generation, baseline.latestCheckpoint);
        }
      },
      onApplied(reduction, metadata) {
        runtimeLog?.market(reduction.state.snapshot, reduction.update.kind, activeSetupRef.current);
        const companyCoordinator = companyCoordinatorRef.current;
        if (reduction.update.kind === "tick-batch") {
          for (const frame of reduction.update.frames) {
            if (Object.keys(frame.auctionPoints).length) runtimeLog?.opening(reduction.state.snapshot.day, frame.events);
            companyCoordinator?.acceptFrame(frame, metadata);
          }
        } else {
          companyCoordinator?.acceptCivil(reduction.update, metadata);
          clearPlayerOrders();
          void refreshPlayerOrders();
          mirrorAuthorizedCheckpoint(reduction.state.cursor.generation, {
            seq: reduction.update.update.seq_to,
            settledDate: reduction.update.update.boundary.settled_date,
          });
          const { generation: civilGeneration, seq: settledSeq } = reduction.state.cursor;
          const settledDate = reduction.update.update.boundary.settled_date;
          const completedDays = reduction.state.snapshot.day;
          const nextTiming = reduction.state.snapshot.day_timing;
          if (nextTiming !== undefined) {
            setPendingNextDayGranularity(
              nextTiming.pending_next_day
                ? (nextTiming.pending_next_day.ticks_per_day <= 300 ? "1m" : nextTiming.pending_next_day.ticks_per_day <= 2000 ? "10s" : "1s")
                : null,
            );
            if (
              nextTiming.ticks_per_day !== activeSetupRef.current.ticks_per_day
              || nextTiming.auction_ticks !== activeSetupRef.current.auction_ticks
              || nextTiming.closing_auction_ticks !== activeSetupRef.current.closing_auction_ticks
            ) {
              const updatedSetup: SessionSetup = {
                ...activeSetupRef.current,
                ticks_per_day: nextTiming.ticks_per_day,
                auction_ticks: nextTiming.auction_ticks,
                closing_auction_ticks: nextTiming.closing_auction_ticks,
              };
              activeSetupRef.current = updatedSetup;
              setActiveSetup(updatedSetup);
              const label = nextTiming.ticks_per_day <= 300 ? "1分钟/tick" : nextTiming.ticks_per_day <= 2000 ? "10秒/tick" : "1秒/tick";
              setNotice(`新交易日已切换为 ${label}`);
            }
            configureMarketTiming({
              ticks_per_day: nextTiming.ticks_per_day,
              auction_ticks: nextTiming.auction_ticks,
              closing_auction_ticks: nextTiming.closing_auction_ticks,
              day_start_tick: nextTiming.day_start_tick,
            });
          }
          const waitCheckpointIdle = host.waitCheckpointIdle?.bind(host);
          if (dayEndFileTargetRef.current === null && waitCheckpointIdle !== undefined) {
            void waitCheckpointIdle().then(() => {
              if (host === hostRef.current && checkpointGeneration === civilGeneration) {
                runtimeLog?.record(`快速槽写入完成 · ${settledDate} · 已完成 ${completedDays} 个交易日 · seq ${settledSeq}`);
                setNotice(`日终存档已更新（浏览器快速槽） · ${settledDate}`);
              }
            }, (saveError: unknown) => {
              if (host === hostRef.current && checkpointGeneration === civilGeneration) {
                const message = `${settledDate} 日终存档未确认写入：${saveError instanceof Error ? saveError.message : String(saveError)}`;
                runtimeLog?.failure(message);
                setNotice(message);
              }
            });
          }
        }
        acceptReductionRef.current(reduction);
        void quickTrading.advance(reduction.state.snapshot, splitObservation({
          frames: reduction.update.kind === "tick-batch" ? reduction.update.frames : [],
          playerWorkingOrders: reduction.state.playerWorkingOrders,
          playerOrdersReady: reduction.state.playerOrdersReady,
        }));
        const newlyAcceptedOrders: { code: string; id: number }[] = [];
        if (reduction.update.kind === "tick-batch") {
          for (const frame of reduction.update.frames) {
            for (const { event } of frame.facts) {
              if ("OrderAccepted" in event && event.OrderAccepted.account === "0") {
                newlyAcceptedOrders.push({ code: event.OrderAccepted.code, id: event.OrderAccepted.id });
              }
            }
          }
        }
        if (cancelAllSweepRef.current.armed) {
          const armedGen = cancelAllSweepRef.current.generation;
          cancelAllSweepRef.current = { armed: false, generation: 0 };
          if (armedGen === saveSelectionGenerationRef.current && newlyAcceptedOrders.length > 0 && hostRef.current) {
            void quickTrading.cancelAll(newlyAcceptedOrders).catch((err: unknown) => {
              setNotice(`补撤同拍在途挂单失败：${err instanceof Error ? err.message : String(err)}`);
            });
          }
        }
        const playerOrderChanged = reduction.update.kind === "tick-batch" && reduction.update.frames.some((frame) =>
          frame.facts.some(({ event }) =>
            ("OrderAccepted" in event && event.OrderAccepted.account === "0")
            || ("OrderCanceled" in event && event.OrderCanceled.account === "0")
            || ("IntentRejected" in event && event.IntentRejected.account === "0")
            || ("Trade" in event && (event.Trade.maker === "0" || event.Trade.taker === "0")),
          ),
        );
        if (playerOrderChanged) {
          clearCancelingOrderIds();
        }
        if (reduction.update.kind === "tick-batch") {
          const frames = reduction.update.frames;
          if (frames.some((frame) => playerOrderFactsRequireRefresh(frame.facts))) {
            void refreshPlayerOrders();
          }
        }
        const matchedBarrier = reduction.effects.find((effect) => effect.kind === "civil-barrier" && (
          (effect.barrier === "AfterClose" && pausePreferencesRef.current.pauseAfterClose)
          || (effect.barrier === "BeforeOpen" && pausePreferencesRef.current.pauseBeforeOpen)
        ));
        if (matchedBarrier !== undefined && matchedBarrier.kind === "civil-barrier") {
          store.dispatch(setRunning(false));
          setNotice(`已暂停：${matchedBarrier.message}，等待继续`);
        }
      },
      onFailure(failure) {
        fatalHostErrorRef.current(failure);
      },
    });
  }

  useSessionHostLifecycle({ hostRef, initialSaveSourceRef, dayEndPersistenceRef, platform: startup, autoOrderMgrRef, sessionReplacementGateRef,
    saveSelectionGenerationRef, playerOrderRefreshGateRef, hostUpdateRef, fatalHostErrorRef, stopStartupRef, returningToStartupRef,
    startupTarget, sessionSetup, preSimulationDays, setInitializationCommitting, speed, pauseAfterClose, pauseBeforeOpen, TRADING_E2E_MODE, pausePreferencesReady,
    malformedProtocolFixture,
    setIndicatorCalculator, configureMarketTiming, setActiveSetup, setStartDateDraft, setFloatAllocationDraft, setInitialAllocation, setDeliveryModes, setDeliveryModeState,
    setStartupProgress, setNotice, pendingSessionNoticeRef, setReady, setError, onSpawnFailure, setHostBaselineReady, refreshPlayerOrders, getQuickArchive, connectProtocol,
    disconnectProtocol() {
      dayTimingUnsubRef.current?.();
      dayTimingUnsubRef.current = null;
      companyCoordinatorRef.current?.dispose();
      companyCoordinatorRef.current = null;
      protocolCoordinatorRef.current = null;
    },
    onRunning: (value) => { store.dispatch(setRunning(value)); },
    onAutoTriggered: (id) => { store.dispatch(markTriggered(id)); },
  });

  const pausePreferences = usePausePreferences({ hostRef, pauseAfterClose, pauseBeforeOpen, storage: persistence.pauseStorage,
    apply(preferences) {
      store.dispatch(setPauseAfterClose(preferences.pause_after_close));
      store.dispatch(setPauseBeforeOpen(preferences.pause_before_open));
    },
    onReady: () => setPausePreferencesReady(true),
    onError: setError,
  });

  useEffect(() => {
    setSpeedMetrics(null);
    setSpeedMetricsError(null);
  }, [running]);

  useSpeedMetricsPolling({ hostRef, ready, speed, running, pollingGeneration: speedMetricsPollingGeneration,
    requestGate: speedMetricsRequestGateRef.current, loadInProgress: speedMetricsLoadInProgressRef,
    onMetrics: setSpeedMetrics, onError: setSpeedMetricsError });

  // 一个浏览器中可能同时打开多个游戏页。隐藏页继续以 720x/MAX 运算会与当前页
  // 抢占全部 CPU，并让可见页的 K 线看似停止；隐藏时暂停宿主，重新可见时按 UI
  // 的运行状态恢复。游戏状态仍保留在各自 Worker 中，不会重建或丢失。
  useEffect(() => {
    // 共享 Server 的运行状态不能被任一页面切到后台所改变。
    if (startupTarget.kind === "remote" || (!ready && preSimulationDays > 0)) return;
    const syncHostVisibility = () => {
      if (hostRef.current) void sessionControls.syncVisibility(document.hidden);
    };
    document.addEventListener("visibilitychange", syncHostVisibility);
    return () => document.removeEventListener("visibilitychange", syncHostVisibility);
  }, [hostRef, sessionControls, startupTarget, ready, preSimulationDays]);

  useEffect(() => {
    refreshDailyChart();
  }, [chartCode, refreshDailyChart]);

  const saveCommands = useSaveCommands({ hostRef, initialSaveSourceRef, dayEndPersistenceRef, autoOrderMgrRef,
    isSharedMarket: startupTarget.kind === "remote", restorePolicy: startup.restorePolicy(startupTarget),
    sessionReplacementGateRef, saveSelectionGenerationRef, dayEndFileTargetRef, playerOrderRefreshGateRef,
    speedMetricsLoadInProgressRef, speedMetricsRequestGateRef, fatalHostErrorRef,
    activeSetup, startDateDraft, floatAllocationDraft, reportFrequencyDraft, companyDraft, newGameFeatures, loadFromFile, selectDayEndFileTarget, getQuickArchive,
    resetMarketHistory, configureMarketTiming, refreshPlayerOrders, clearPlayerOrders, setNotice, setError, setReady, pendingSessionNoticeRef, setSessionSetup,
    setActiveSetup, setStartDateDraft, setFloatAllocationDraft, setInitialAllocation, setStartDateError, setSpeedMetricsPollingGeneration,
    setSpeedMetrics, setSpeedMetricsError });
  const { recoverFromFile, noticeSavePolicy: handleSave, load: handleLoad, selectFile: handleSaveFile,
    loadFile: handleLoadFile, newGame: handleNewGame } = saveCommands;

  const handlePauseToggle = useCallback(() => { if (canControlMarket) void sessionControls.toggleRunning(); }, [canControlMarket, sessionControls]);
  const handleSpeedChange = useCallback((value: number) => { if (canControlMarket) void sessionControls.setSpeed(value); }, [canControlMarket, sessionControls]);

  const handleDeliveryModeChange = useCallback((mode: DeliveryMode) => {
    const host = hostRef.current;
    if (!host) return;
    try {
      if (!host.capabilities.deliveryModes.includes(mode) || !host.setDeliveryMode) {
        throw new Error(`当前宿主不支持 ${mode} 刷新模式`);
      }
      host.setDeliveryMode(mode);
      setDeliveryModeState(mode);
      setNotice(`已切换为${DELIVERY_MODE_LABELS[mode]}`);
    } catch (deliveryError) {
      setNotice(`Publisher 模式切换失败：${deliveryError instanceof Error ? deliveryError.message : String(deliveryError)}`);
    }
  }, [hostRef, setNotice]);

  const queryCompanyReports = useCallback((companyId: string, cursor: string | null) => {
    void companyCoordinatorRef.current?.query({ companyId, cursor });
  }, []);

  const advanceCivilDay = useCallback(async () => {
    const host = hostRef.current;
    if (!host?.endCivilDay) {
      setNotice("当前宿主不支持手动推进模拟自然日");
      return;
    }
    try {
      await host.endCivilDay();
    } catch (advanceError) {
      setNotice(`推进模拟自然日失败：${advanceError instanceof Error ? advanceError.message : String(advanceError)}`);
    }
  }, [hostRef, setNotice]);

  const selectHost = () => { void onSelectHost(stopStartupRef.current); };

  if (returningToStartup) {
    return <div className="app-loading"><p role="status" aria-live="polite">正在结束当前启动，等待已提交的日终存档写入完成；完成前不会启动另一局…</p></div>;
  }
  if (error) {
    const timeout = typeof error !== "string" && error.code === "WASM_WORKER_INIT_TIMEOUT";
    const engineFailure = timeout || (typeof error !== "string" && error.code === "WASM_MODULE_LOAD");
    return <>
      <FatalHostError error={error} mode={startupTarget.kind} startupLog={ready ? undefined : startupLog.map(entry => entry.line)}
        title={timeout ? "游戏启动超时" : engineFailure ? "行情引擎加载失败" : undefined}
        description={engineFailure ? "请刷新页面重试。如果仍然无法启动，请复制错误反馈。无需删除存档。" : undefined}
        onRetry={() => window.location.reload()} gameTick={store.getState().snapshot.snapshot?.tick} gameGeneration={snapshotGeneration === null ? undefined : snapshotGeneration} />
      {!engineFailure && <section aria-label="宿主启动恢复">
        <p>重新选择将结束当前内存会话，丢失未保存的日内进度；不会重读快速槽，也不会无缝迁移。</p>
        <Button onClick={selectHost}>返回启动选择</Button>
        {startupReturnError !== null && <p role="alert">{startupReturnError}</p>}
      </section>}
      {!engineFailure && startupTarget.kind !== "remote" && <section aria-label="存档错误恢复">
        <p>不会自动忽略坏档或改写原档；可明确创建新游戏，或选择另一份日终存档。</p>
        <Button onClick={handleNewGame}>创建新游戏</Button>
        <Button onClick={() => void recoverFromFile()}>选择其他日终存档</Button>
      </section>}
      {notice !== null && <p role="status">{notice}</p>}
    </>;
  }
  if (!ready || !hostBaselineReady || !hasSnapshot) {
    return <div className="app-loading">
      <StartupStatus startedAt={startedAt} log={startupLog} canReload={!initializationCommitting} />
      {notice !== null && <p role="status" aria-live="polite">{notice}</p>}
      <Button disabled={initializationCommitting} onClick={selectHost}>取消加载，返回启动选择</Button>
      {startupReturnError !== null && <p role="alert">{startupReturnError}</p>}
    </div>;
  }

  const companyActions = {
    initialCivilDate: activeSetup.start_date,
    companySystemEnabled: activeSetup.company_system !== undefined,
    onCompanyQuery: queryCompanyReports,
    onAdvanceCivilDay: advanceCivilDay,
    contractReadHost: hostRef.current,
  };
  const currentSpeedMetrics = speedMetrics && speedMetricsMatchesUiState(speedMetrics, speed, running)
    ? speedMetrics
    : null;
  const measuredSpeedText = speedMetricsError
    ? "实测不可用"
    : formatMeasuredSpeed(currentSpeedMetrics?.actual_multiplier ?? null);
  const measuredSpeedTitle = speedMetricsError
    ?? (currentSpeedMetrics && !currentSpeedMetrics.running
      ? "模拟已暂停；实际倍率为 0x"
      : currentSpeedMetrics?.actual_multiplier !== null && currentSpeedMetrics?.actual_multiplier !== undefined
        ? `最近 ${currentSpeedMetrics.sample_duration_ms}ms 推进 ${currentSpeedMetrics.sample_ticks} tick；实际倍率按 tick/现实秒计算`
        : "等待完成首个至少 500ms 的采样窗口");

  const userPanelProps: UserPanelProps = {
    running, pauseAfterClose, pauseBeforeOpen,
    pausePreferencesPending: !canControlMarket || pausePreferences.pending,
    deliveryMode, deliveryModes, deliveryLabels: DELIVERY_MODE_LABELS,
    onPauseAfterCloseChange: (value) => { if (canControlMarket) void pausePreferences.changePreferences({ pause_after_close: value, pause_before_open: pauseBeforeOpen }); },
    onPauseBeforeOpenChange: (value) => { if (canControlMarket) void pausePreferences.changePreferences({ pause_after_close: pauseAfterClose, pause_before_open: value }); },
    onDeliveryModeChange: handleDeliveryModeChange,
    onSave: () => void handleSave(),
    loadDisabled: !canControlMarket,
    onLoad: startupTarget.kind === "remote" ? undefined : () => void handleLoad(),
    onSaveFile: () => void handleSaveFile(),
    onLoadFile: () => { if (canControlMarket) void handleLoadFile(); },
  };

  return (
    <QuickTradingContext.Provider value={{ trading: quickTrading, notice: setNotice, open: (code, side) => { setTradeCode(code); selectChart(code); setDesktopTradeSide(side); if (orientation === "portrait") openTradeSheet(); else changeDesktopTradingOpen(true); } }}>
    <div
      className={`app-root ${orientation === "portrait" ? "layout-mobile" : "layout-desktop"}${theme === "dark" ? " bp6-dark" : ""}`}
      data-theme={theme}
      data-engine-ready={ready && hostBaselineReady}
    >
      <ClockMarker />
      {/* 顶栏 */}
      <header className="top-bar">
        <div className="mobile-brand-bar">
          <button type="button" aria-label="打开我的与存档" onClick={() => switchMobileTab("user")}><span aria-hidden="true">☰</span></button>
          <ConnectedMobileGameClock />
          <strong>{mobilePrimaryTitle(mobileTab, securityBrowser.view)}</strong>
          <span className="mobile-head-tools">
            <MobileRunToggle running={running} disabled={!canControlMarket} onToggle={handlePauseToggle} variant="global" />
            <MobileSpeedSelect
              speed={speed}
              disabled={!canControlMarket}
              measuredSpeed={measuredSpeedText}
              measuredSpeedTitle={measuredSpeedTitle}
              onChange={handleSpeedChange}
            />
          </span>
        </div>
        <div className="brand"><span className="desktop-brand-mark" aria-hidden="true">行情</span>股票模拟<span className="desktop-brand-caption">交易终端</span></div>
        <div className="controls">
          <div className="status-group status-clock" role="group" aria-label="游戏时间">
            <DesktopDayTag />
            <span className={`session-status ${running ? "is-running" : "is-paused"}`} aria-live="polite">
              <i aria-hidden="true" />{running ? "交易中" : "已暂停"}
            </span>
          </div>
          <div className="status-group status-run" role="group" aria-label="模拟运行">
            <Button className="simulation-button" disabled={!canControlMarket} intent={running ? "danger" : "success"} onClick={handlePauseToggle}>{running ? "暂停" : "继续"}</Button>
            <span className="label">速度</span>
            <HTMLSelect className="speed-select" aria-label="速度倍率" disabled={!canControlMarket} value={speed === Infinity ? "Infinity" : String(speed)} onChange={(e) => {
              const raw = e.target.value;
              const v = raw === "Infinity" ? Infinity : Number(raw);
              handleSpeedChange(v);
            }} options={[
              { label: "1x", value: "1" },
              { label: "2x", value: "2" },
              { label: "3x", value: "3" },
              { label: "5x", value: "5" },
              { label: "10x", value: "10" },
              { label: "30x", value: "30" },
              { label: "60x", value: "60" },
              { label: "180x", value: "180" },
              { label: "360x", value: "360" },
              { label: "720x", value: "720" },
              { label: "MAX", value: "Infinity" },
            ]} />
            <output className={`speed-actual ${speedMetricsError ? "is-error" : ""}`} title={measuredSpeedTitle}>
              {measuredSpeedText}
            </output>
            {hostRef.current?.setNextDayTickTiming !== undefined && (() => {
              const currentGranularity: SimulationTickGranularity =
                activeSetup.ticks_per_day <= 300 ? "1m" : activeSetup.ticks_per_day <= 2000 ? "10s" : "1s";
              const selectedGranularity = pendingNextDayGranularity ?? currentGranularity;
              const labelMap: Record<SimulationTickGranularity, string> = { "1s": "1秒/t", "10s": "10秒/t", "1m": "1分/t" };
              return (
                <>
                  <span className="label" title="热切换每 tick 代表的游戏时间：对齐时间颗粒度后于本 tick 之后自动生效，并直接写入存档">步长</span>
                  <HTMLSelect
                    className="speed-select"
                    aria-label="仿真步长热切换"
                    disabled={!canControlMarket || schedulingTickTiming}
                    value={selectedGranularity}
                    onChange={(e) => {
                      const next = e.target.value as SimulationTickGranularity;
                      const scheduler = hostRef.current?.setNextDayTickTiming;
                      if (!scheduler) return;
                      setSchedulingTickTiming(true);
                      void scheduler(TICK_GRANULARITY_SPECS[next]).then((result) => {
                        const pending = result.pending_next_day;
                        const nextPending = pending
                          ? (pending.ticks_per_day <= 300 ? "1m" : pending.ticks_per_day <= 2000 ? "10s" : "1s")
                          : null;
                        setPendingNextDayGranularity(nextPending);
                        const savedSuffix = result.persisted_to_save ? "，配置已写入存档" : "";
                        setNotice(
                          nextPending
                            ? `已预约热切换为 ${labelMap[nextPending]}（本 tick 对齐时间颗粒度后自动生效${savedSuffix}）`
                            : `已恢复保持 ${labelMap[currentGranularity]}${savedSuffix}`,
                        );
                      }, (err: unknown) => {
                        setNotice(`切换步长失败：${err instanceof Error ? err.message : String(err)}`);
                      }).finally(() => {
                        setSchedulingTickTiming(false);
                      });
                    }}
                    options={[
                      { label: "1秒/t", value: "1s" },
                      { label: "10秒/t", value: "10s" },
                      { label: "1分/t", value: "1m" },
                    ]}
                  />
                  {pendingNextDayGranularity !== null && (
                    <span className="label" style={{ color: "var(--accent, #2563eb)", fontWeight: 600 }} title="将在下一交易日开盘生效">
                      次日→{labelMap[pendingNextDayGranularity]}
                    </span>
                  )}
                </>
              );
            })()}
            {showRenderFps && <RenderFpsReadout />}
          </div>
          <div className="status-group status-tools">
            <Button className="theme-toggle" minimal onClick={() => store.dispatch(setTheme(theme === "light" ? "dark" : "light"))} title="切换主题">{theme === "light" ? "🌙" : "☀️"}</Button>
            <Button className="settings-entry" minimal onClick={() => setDesktopView("settings")}>游戏与存档</Button>
          </div>
        </div>
      </header>

      <WorkspaceGrid orientation={orientation} desktopView={desktopView} securityView={securityBrowser.view} onDesktopViewChange={setDesktopView} onTradeCurrent={() => openDesktopTrade()} desktopTradingOpen={desktopTradingOpen} onDesktopTradingOpenChange={changeDesktopTradingOpen} stockList={<ConnectedTerminalStockList browser={securityBrowser} onSelect={selectStock} />} data-mobile-tab={mobileTab} data-mobile-detail={mobileDetail ? "1" : "0"}>
        {/* 行情表（AG Grid） */}
        <Card className="panel market-panel" id="section-market" tabIndex={-1} aria-label="行情列表">
          <h3 className="panel-title">行情</h3>
          <ConnectedEtfStabilizationStatus />
          <ConnectedMarketPanel browser={securityBrowser} stocks={activeSetup.stocks} onSelect={selectStock} onOpen={(code) => { selectStock(code); setDesktopView("stock"); }} />
        </Card>

        {/* 分时走势图 + 股票详情头 + 盘口 */}
        <Card className="panel chart-panel" id="section-trade">
          <ConnectedChartPanel stock={chartStock} browser={securityBrowser} chartPeriod={chartPeriod} setChartPeriod={(period) => dispatchMobileUi({ type: "select-period", period })} klineDays={klineDays} onTrade={openDesktopTrade} />
        </Card>

        <Card className="panel company-panel-shell" id="section-company">
          <h3 className="panel-title">公司信息</h3>
          <ConnectedCompanyPanel stockContext={orientation === "landscape"} etfConfig={activeSetup.etf_market} {...companyActions} />
        </Card>

        {/* 委托面板 + 自动单（移动端为底页弹出） */}
        <Card
          ref={tradeSheetRef}
          className={`panel order-panel ${orientation === "portrait" ? "mobile-sheet" : ""} ${tradeSheetOpen ? "sheet-open" : ""}`}
          id="section-order"
          data-trade-side={orientation === "landscape" ? desktopTradeSide : undefined}
          role={orientation === "portrait" && tradeSheetOpen ? "dialog" : undefined}
          aria-modal={orientation === "portrait" && tradeSheetOpen ? true : undefined}
          aria-hidden={orientation === "portrait" && !tradeSheetOpen ? true : undefined}
          hidden={orientation === "portrait" && !tradeSheetOpen}
          aria-label={orientation === "portrait" ? "交易面板" : undefined}
        >
          <h3 className="panel-title">委托下单</h3>
          <QuickTradingPanel trading={quickTrading} code={tradeCode} setup={activeSetup} side={desktopTradeSide} onSideChange={setDesktopTradeSide} onSelect={(code) => { setTradeCode(code); selectChart(code); }} notice={setNotice} />

          <section className="player-orders" aria-labelledby="player-orders-title">
            <h4 id="player-orders-title" className="auto-title">当前活动委托 <Button small disabled={cancelAllPending} loading={cancelAllPending} onClick={() => void cancelAllOrders()}>取消所有</Button></h4><p className="trade-timing-note">撤销本人全部股票的买卖挂单；自动保持开启。撤单结果以引擎受理为准。</p>
            {playerOrders.length === 0 ? (
              <p className="player-orders-empty">暂无活动委托；限价单未成交时会显示在这里。</p>
            ) : (
              <ul className="player-order-list">
                {playerOrders.map((order) => (
                  <li key={`${order.code}-${order.id}`} className="player-order-item" data-order-venue={order.venue}>
                    <span className="player-order-id">#{order.id}</span>
                    <span className={order.side === "Buy" ? "up" : "down"}>{order.side === "Buy" ? "买" : "卖"}</span>
                    <span className="mono">{order.code}</span>
                    <span className="num">{yuan(order.price)} 元 · {order.remainingQty} 股</span>
                    <span className="player-order-freeze">{order.frozen === "Cash" ? "资金已冻结" : "股份已冻结"}</span>
                    <Button small minimal intent="warning" loading={cancelingOrderIds.has(order.id)} disabled={cancelingOrderIds.has(order.id)} onClick={() => void cancelPlayerOrder(order)}>撤单</Button>
                  </li>
                ))}
              </ul>
            )}
          </section>

          {/* 条件单 */}
          <div className="auto-order-section">
            <h4 className="auto-title">条件单</h4>
            <div className="auto-form">
              <HTMLSelect value={autoType} onChange={(e) => setAutoType(e.target.value as AutoOrderType)}
                options={(Object.keys(AUTO_ORDER_LABELS) as AutoOrderType[]).map((t) => ({ label: AUTO_ORDER_LABELS[t], value: t }))} />
              <label><span className="sr-only">条件单触发价（元）</span><input className="auto-input" type="text" value={autoTrigger} aria-invalid={Boolean(autoFieldErrors.price)} aria-describedby={autoFieldErrors.price ? "auto-price-error" : undefined} onChange={(e) => setAutoTrigger(e.target.value)} placeholder="触发价（元）" />{autoFieldErrors.price && <span id="auto-price-error" className="field-error" role="alert">{autoFieldErrors.price}</span>}</label>
              <label><span className="sr-only">条件单数量（股）</span><input className="auto-input" type="text" value={autoQty} aria-invalid={Boolean(autoFieldErrors.quantity)} aria-describedby={autoFieldErrors.quantity ? "auto-quantity-error" : undefined} onChange={(e) => setAutoQty(e.target.value)} placeholder="数量（股）" />{autoFieldErrors.quantity && <span id="auto-quantity-error" className="field-error" role="alert">{autoFieldErrors.quantity}</span>}</label>
              <Button small intent="primary" onClick={addAuto}>添加</Button>
            </div>
            {autoFieldErrors.code && <p className="field-error" role="alert">{autoFieldErrors.code}</p>}
            <div className="auto-list">
              {autoOrders.length === 0 && <span className="auto-empty">暂无条件单</span>}
              {autoOrders.map((o) => (
                <div key={o.id} className={`auto-item ${o.triggered ? "triggered" : ""} ${!o.enabled ? "disabled" : ""}`}>
                  <Switch checked={o.enabled} onChange={() => { store.dispatch(toggleAutoOrder(o.id)); autoOrderMgrRef.current?.toggle(o.id); }} />
                  <span>{AUTO_ORDER_LABELS[o.type]}</span>
                  <span className="mono">{o.code}</span>
                  <span className="num">{yuan(o.triggerPrice)} 元</span>
                  <span className="num">{o.qty} 股</span>
                  {o.triggered && <span className="triggered-tag">已触发</span>}
                  <Button small minimal intent="danger" onClick={() => { store.dispatch(removeAutoOrder(o.id)); autoOrderMgrRef.current?.remove(o.id); }}>删除</Button>
                </div>
              ))}
            </div>
            {autoOrders.some((o) => o.triggered) && (
              <Button small minimal onClick={() => {
                autoOrderMgrRef.current?.clearTriggered();
                store.dispatch(clearTriggeredOrders());
              }}>清除已触发</Button>
            )}
          </div>

          {/* 移动端底页关闭按钮 */}
          {orientation === "portrait" && (
            <button className="sheet-close" type="button" onClick={closeTradeSheet}>收起交易面板</button>
          )}
        </Card>

        {/* 持仓 */}
        <Card className="panel pos-panel" id="section-positions">
          <h3 className="panel-title">持仓</h3>
          <PositionsPanel onOpenMarket={() => orientation === "landscape" ? setDesktopView("quotes") : switchMobileTab("market")} />
        </Card>

        {/* 分时成交 */}
        <Card className="panel trades-panel" id="section-trades">
          <h3 className="panel-title">{desktopView === "stock" ? chartCode : "全市场"} 分时成交</h3>
          <TradesPanel code={desktopView === "stock" ? chartCode : undefined} />
        </Card>

        <Card className="panel user-panel" id="section-user">
          <h3 className="panel-title">我的</h3>
          <SettingsCenter
            user={userPanelProps}
            theme={theme}
            onThemeChange={(value) => store.dispatch(setTheme(value))}
            indicatorDataSource={indicatorDataSource}
            onIndicatorDataSourceChange={(value) => store.dispatch(setIndicatorDataSource(value))}
            showRenderFps={showRenderFps}
            onShowRenderFpsChange={(value) => store.dispatch(setShowRenderFps(value))}
            currentGame={<section className="new-game-panel" aria-label={startupTarget.kind === "remote" ? "共享市场管理" : "当前局开局配置"}>
              <p>模拟起始日期：{activeSetup.start_date} · 财报频率：{activeSetup.report_frequency === undefined || activeSetup.report_frequency === "Quarterly" ? "季度财报" : "月度财报"} · 公司系统：{activeSetup.company_system === undefined ? "关闭" : "已启用"}</p>
              <p>
                市场机制：宽基 ETF（{activeSetup.etf_market !== undefined ? `${activeSetup.etf_market.etf_code} 已启用` : "关闭"}）· 平准基金（{activeSetup.stabilization_fund !== undefined ? "已启用" : "关闭"}）· 仿真步长（{activeSetup.ticks_per_day <= 300 ? "1分钟/tick" : activeSetup.ticks_per_day <= 2000 ? "10秒/tick" : "1秒/tick"}）
              </p>
              <p>交易税费：{formatTradingFeesSummary(activeSetup.config)}</p>
              <InitialAllocationSummary allocation={initialAllocation} />
              <MarketMonitorPanel
                snapshot={marketMonitor}
                loading={marketMonitorLoading}
                error={marketMonitorError}
                onRefresh={refreshMarketMonitor}
              />
            </section>}
            session={<><RuntimeDiagnostics /><ReturnToStartupControl onSelectHost={onSelectHost} stopSession={stopStartupRef.current} error={startupReturnError} /></>}
          />
        </Card>
      </WorkspaceGrid>
      {orientation === "landscape" && <footer className="desktop-account-bar" aria-label="模拟账户摘要">
        <span className="desktop-account-label">模拟账户</span>
        <DesktopAssets />
        <span className="desktop-account-note">行情量：手 · 委托量：股</span>
      </footer>}

      {DevNpcInspector !== null && hostRef.current?.capabilities.npcDecisionDiagnostics === true && <section>
        <Button disabled={hostRef.current?.capabilities.npcDecisionDiagnostics !== true}
          title="仅当当前后端以诊断 feature 的 debug 构建明确启用时可用"
          onClick={() => setShowNpcInspector((shown) => !shown)}>当前局 NPC 诊断</Button>
        {showNpcInspector && hostRef.current !== null && <Suspense fallback={<p role="status">正在加载当前局诊断视图…</p>}>
          <DevNpcInspector key={snapshotGeneration ?? "pending"} host={hostRef.current} timelineGeneration={snapshotGeneration} />
        </Suspense>}
      </section>}

      {/* 移动端浮动交易按钮（贴 ref .ctrl-btn） */}
      {orientation === "portrait" && (
        <>
        <MobileDetailLayer ui={mobileUi}>
            <ConnectedMobileDetail stock={chartStock} marketControlsDisabled={!canControlMarket} browser={securityBrowser} klineDays={klineDays} setKlineDays={setKlineDays} period={mobileUi.chartPeriod} infoTab={mobileUi.infoTab} speed={speed} measuredSpeed={measuredSpeedText} measuredSpeedTitle={measuredSpeedTitle} running={running} {...companyActions} onPeriodChange={(period) => dispatchMobileUi({ type: "select-period", period })} onInfoTabChange={showDetailInfo} onSpeedChange={handleSpeedChange} onPauseToggle={handlePauseToggle} onBack={() => dispatchMobileUi({ type: "back" })} onSelect={selectStock} />
        </MobileDetailLayer>
        <nav className="mobile-tabbar mobile-main-tabbar" aria-label="主导航">
          {MOBILE_PRIMARY_NAV.map(([tab, label]) => (
            <button key={tab} type="button" aria-current={mobileTab === tab ? "page" : undefined} aria-expanded={tab === "trades" ? tradeSheetOpen : undefined} aria-controls={tab === "trades" ? "section-order" : undefined} className={`tab-btn ${mobileTab === tab ? "active" : ""}`} onClick={() => {
              if (tab === "trades") openTradeSheet();
              else switchMobileTab(tab);
            }}>
              <span className={`tab-icon tab-icon-${tab}`} aria-hidden="true" />
              <span>{label}</span>
            </button>
          ))}
        </nav>
        {/* 底页遮罩 */}
        {tradeSheetOpen && <button className="sheet-mask" type="button" aria-label="关闭交易面板" onClick={closeTradeSheet} />}
        </>
      )}
      <SpeedMetricsAlert error={speedMetricsError} />
      {notice && <div className="notice" role="status" aria-live="polite">{notice}</div>}
    </div>
    </QuickTradingContext.Provider>
  );
}

function App({ persistence, startup }: { persistence: PersistencePorts; startup: AppStartup }) {
  return <AppRoot renderShell={(props) => (
    <MarketRuntimeProvider autoOrderManagerRef={props.autoOrderMgrRef} setNotice={props.setNotice} hostRef={props.hostRef}>
      <AppShell {...props} persistence={persistence} startup={startup} />
    </MarketRuntimeProvider>
  )} createCredentialStore={persistence.createCredentialStore} startup={startup} />;
}

export default App;

function ConnectedEtfStabilizationStatus() {
  const etfMarket = useSelector((state: RootState) => state.snapshot.snapshot?.etf_market);
  const etfLastPrice = useSelector((state: RootState) =>
    etfMarket !== undefined ? state.snapshot.snapshot?.markets[etfMarket.code]?.last_price : undefined,
  );
  const stabilizationFund = useSelector(
    (state: RootState) => state.snapshot.snapshot?.stabilization_fund,
  );
  const liveEtfMarket = (() => {
    if (etfMarket === undefined || etfLastPrice === undefined) return etfMarket;
    const iopvCents = Number(etfMarket.iopv);
    const priceCents = Number(etfLastPrice);
    if (!(iopvCents > 0) || !(priceCents > 0)) return etfMarket;
    return {
      ...etfMarket,
      premium_bp: Math.round(((priceCents - iopvCents) * 10_000) / iopvCents),
    };
  })();
  return <EtfStabilizationStatus etfMarket={liveEtfMarket} stabilizationFund={stabilizationFund} />;
}
