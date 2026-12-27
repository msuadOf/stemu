import { scheduleDeadline } from "../../../../packages/libos/browser/browser-transport.ts";
import { parseNewGameFeatureSupport, type NewGameFeatureSupport } from "./new-game-features.ts";
import { monotonicNow, timeOrigin } from "../../../../packages/libos/browser/host-time.ts";
import { acceptAuthorityExtensionResult } from "./authority-extension-result.ts";
import { readArchiveShutdownFailure, type ArchiveShutdownFailure } from "./wasm-checkpoint-shutdown.ts";
import { WASM_SHUTDOWN_BUDGET_MS } from "./wasm-shutdown-budget.ts";
import { acceptAuthorityContractResult } from "./authority-contract-result.ts";
import { ObserverLease } from "./observer-resync.ts";
import { isRecoverableAuthorityFailure } from "./protocol-failure.ts";
import { isNewObserverDelivery, observerOrdinal as publicationOrdinal, runObserverResync } from "./observer-resync.ts";
import { checkRightsSubscriptionFailure, createRightsSubscription } from "./rights-subscription.ts";
import type { CatalogResolver } from "./catalog-resolver.ts";
import { createCompanyReadQueries } from "./company-read.ts";
import { createCompanyWriteCommands, type CompanyWriteCommands } from "./company-write.ts";
import type {
  PublicReportPage,
  PublicReportQuery,
  PublicReportSummary,
  SessionSetup,
  StockCode,
  HistoricalStockData,
} from "../types/engine.ts";
import { wireIntentOf } from "./protocol/stock-identity.ts";
import type { DayTickTiming } from "../types/generated/DayTickTiming.ts";
import type { SnapshotDayTiming } from "../types/generated/SnapshotDayTiming.ts";
import type { PausePreferences } from "../types/generated/PausePreferences.ts";
import { parseSaveSlot } from "../save/save-schema.ts";
import type { InitialArchive } from "../save/quick-start.ts";
import type { EngineHost, IndicatorCapabilities, SpeedMetrics } from "./engine-host.ts";
import type { IntradayAverageCurveInput, IntradayAverageInput, IntradayAverageResult, PersonalTradeConfirmation } from "./engine-host.ts";
import type { CurrentMinuteHistoryRequest, CurrentMinuteHistoryResponse } from "./current-minute-history.ts";
import type { MarketHistoryRequest, MarketHistoryPage } from "./market-history.ts";
import type { PersonalTradeHistoryRequest, PersonalTradeHistoryPage } from "./personal-trade-history.ts";
import { normalizeCurrentMinuteHistoryRequest, normalizeCurrentMinuteHistoryResponse, wireCurrentMinuteHistoryRequest } from "./current-minute-history.ts";
import { normalizeMarketHistoryRequest, normalizeMarketHistoryPage, wireMarketHistoryRequest } from "./market-history.ts";
import { normalizePersonalTradeHistoryRequest, normalizePersonalTradeHistoryPage, wirePersonalTradeHistoryRequest } from "./personal-trade-history.ts";
import { normalizeConfirmationCursor, normalizeIntradayAverageCurveInput, normalizeIntradayAverageCurveResult, normalizeIntradayAverageInput, normalizeIntradayAverageResult, normalizePersonalTradeConfirmations } from "./intraday-average.ts";
import { prepareBaselineUpdate, createProtocolUpdate, type HostFailure, type HostUpdate, UI_TARGET_HZ } from "./host-update.ts";
import { parseIsoDate } from "./protocol/wire-values.ts";
import { normalizePublicReportById, normalizePublicReportPage } from "./serde-normalize.ts";
import { assertValidSpeedMultiplier, parseSpeedMetrics } from "./speed.ts";
import { normalizePlayerWorkingOrders, type PlayerWorkingOrder } from "./player-working-orders.ts";
import { parseHostFailure } from "./protocol-failure.ts";
import { parseNpcDecisionTrace, type NpcDecisionTraceRecord } from "./npc-decision-trace.ts";
import type { IndicatorInput, IndicatorResults } from "../components/indicator-results.ts";
import { normalizeIndicatorInput, normalizeIndicatorResults } from "./indicator-transport.ts";
import { WorkerRequestScope } from "./worker-request.ts";
import { createEngineControlClient, type EngineBusinessPort } from "./engine-control-client.ts";
import { parseHistoricalStockData } from "./stock-history.ts";
import { parseInitialAllocation } from "./initial-allocation.ts";
import { parseMarketMonitor } from "./market-monitor.ts";
import { WasmHostInitializationError } from "./wasm-host-initialization-error.ts";
import type { WasmLifecycleObservation } from "./wasm-lifecycle-observation.ts";
import { InitializationDeadline } from "./initialization-deadline.ts";
import { parseWasmSessionShutdown, type WasmSessionShutdown } from "./wasm-shutdown-report.ts";
import type { WasmFinalRelease, WasmMemoryAdmissionTicket } from "./wasm-document-memory-owner.ts";
import { parseWasmRuntimeOptions, type WasmRuntimeOptions } from "./wasm-runtime-options.ts";
import { wireRecord, wireSafePosInt } from "./wire-codec.ts";

type WorkerMessage = {
  readonly type: string;
  readonly [key: string]: unknown;
};

const record = (value: unknown, where: string) => wireRecord(value, where);

function message(value: unknown): WorkerMessage {
  const parsed = record(value, "Worker 消息");
  if (typeof parsed.type !== "string") throw new Error("Worker 消息缺少 type");
  return parsed as WorkerMessage;
}

const generation = (value: unknown, where: string) => wireSafePosInt(value, where);

function publisherToken(value: unknown): number {
  const token = generation(value, "Browser publisher token");
  if (token > 0xffffffff) throw new Error("Browser publisher token 必须为正 u32");
  return token;
}

function publisherControlAddress(value: unknown): number {
  const address = generation(value, "Browser publisher controlAddress");
  if (address > 0xffffffff || address % 4 !== 0) throw new Error("Browser publisher controlAddress 必须是对齐的 u32 地址");
  return address;
}

export function parseWorkerFailure(value: unknown): HostFailure {
  const source = record(value, "Worker failure");
  const allowed = ["code", "where", "message", "cause", "context", "recoverable", "recoveryActions"];
  const fields = Object.fromEntries(Object.entries(source).filter(([key]) => allowed.includes(key)));
  return parseHostFailure(fields, "worker-host.message");
}

export async function readWorkerSpeedMetrics(requests: WorkerRequestScope, requestId: number, currentGeneration: number): Promise<SpeedMetrics> {
  const response = await requests.request({ type: "speedMetrics", requestId, generation: currentGeneration }, "speedMetrics");
  return parseSpeedMetrics(response.metrics);
}

export async function readWorkerPlayerWorkingOrders(requests: WorkerRequestScope, requestId: number, currentGeneration: number, identity: CatalogResolver): Promise<readonly PlayerWorkingOrder[]> {
  const response = await requests.request({ type: "playerWorkingOrders", requestId, generation: currentGeneration }, "playerWorkingOrders");
  return normalizePlayerWorkingOrders(response.orders, identity);
}

export async function readWorkerStockHistory(requests: WorkerRequestScope, requestId: number, currentGeneration: number, code: StockCode, identity: CatalogResolver): Promise<HistoricalStockData> {
  const response = await requests.request({ type: "stockHistory", requestId, generation: currentGeneration, code: identity.stockId(code) }, "stockHistory");
  return parseHistoricalStockData(response.data, code, identity);
}

export async function requestWorkerIndicators(requests: WorkerRequestScope, requestId: number, currentGeneration: number, input: IndicatorInput): Promise<IndicatorResults> {
  const normalized = normalizeIndicatorInput(input);
  const response = await requests.request({ type: "calculateIndicators", requestId, generation: currentGeneration, ...normalized }, "indicatorsCalculated");
  return normalizeIndicatorResults(response.result, normalized);
}

/** W3 查询面传输：主线程 → Worker → wasm FFI；请求在 worker 内完成
 *  code→StockId 数值化（`wire*Request`，ADR-0041），响应经归一层译回视图词表。 */
export async function requestWorkerMarketHistory(requests: WorkerRequestScope, requestId: number, currentGeneration: number, request: MarketHistoryRequest, identity: CatalogResolver): Promise<MarketHistoryPage> {
  const normalized = normalizeMarketHistoryRequest(request);
  const response = await requests.request({ type: "marketHistory", requestId, generation: currentGeneration, query: wireMarketHistoryRequest(normalized, identity) }, "marketHistory");
  return normalizeMarketHistoryPage(response.page, normalized, identity);
}

export async function requestWorkerCurrentMinuteHistory(requests: WorkerRequestScope, requestId: number, currentGeneration: number, request: CurrentMinuteHistoryRequest, identity: CatalogResolver): Promise<CurrentMinuteHistoryResponse> {
  const normalized = normalizeCurrentMinuteHistoryRequest(request);
  const response = await requests.request({ type: "currentMinuteHistory", requestId, generation: currentGeneration, query: wireCurrentMinuteHistoryRequest(normalized, identity) }, "currentMinuteHistory");
  return normalizeCurrentMinuteHistoryResponse(response.response, normalized, identity);
}

export async function requestWorkerPersonalTradeHistory(requests: WorkerRequestScope, requestId: number, currentGeneration: number, request: PersonalTradeHistoryRequest, identity: CatalogResolver): Promise<PersonalTradeHistoryPage> {
  const normalized = normalizePersonalTradeHistoryRequest(request);
  const response = await requests.request({ type: "personalTradeHistory", requestId, generation: currentGeneration, query: wirePersonalTradeHistoryRequest(normalized, identity) }, "personalTradeHistory");
  return normalizePersonalTradeHistoryPage(response.page, normalized, identity);
}

export async function requestWorkerPersonalTradeConfirmations(requests: WorkerRequestScope, requestId: number, currentGeneration: number, beforeReceipt: string | null = null, identity: CatalogResolver): Promise<readonly PersonalTradeConfirmation[]> {
  const response = await requests.request({ type: "personalTradeConfirmations", requestId, generation: currentGeneration, beforeReceipt: normalizeConfirmationCursor(beforeReceipt) }, "personalTradeConfirmations");
  return normalizePersonalTradeConfirmations(response.confirmations, identity);
}

export async function requestWorkerIntradayAverage(requests: WorkerRequestScope, requestId: number, currentGeneration: number, input: IntradayAverageInput): Promise<IntradayAverageResult | null> {
  const normalized = normalizeIntradayAverageInput(input);
  const response = await requests.request({ type: "calculateIntradayAverage", requestId, generation: currentGeneration, ...normalized }, "intradayAverageCalculated");
  return normalizeIntradayAverageResult(response.result);
}

export async function requestWorkerIntradayAverageCurve(requests: WorkerRequestScope, requestId: number, currentGeneration: number, input: IntradayAverageCurveInput): Promise<readonly (IntradayAverageResult | null)[]> {
  const normalized = normalizeIntradayAverageCurveInput(input);
  const response = await requests.request({ type: "calculateIntradayAverageCurve", requestId, generation: currentGeneration, seriesKey: normalized.seriesKey, samples: normalized.samples }, "intradayAverageCurveCalculated");
  if (response.seriesKey !== normalized.seriesKey) throw new Error("VWAP curve 响应 seriesKey 与请求不匹配");
  return normalizeIntradayAverageCurveResult(response.results, normalized.samples.length, normalized.samples);
}

type WorkerStepDiagnostics = (workerStepNs: number) => void;

function reportStepDiagnosticsFailure(error: unknown): void {
  const reporter = Reflect.get(globalThis, "reportError");
  const failure = new Error("Worker 单步诊断回调失败", { cause: error });
  if (typeof reporter === "function") {
    try { Reflect.apply(reporter, globalThis, [failure]); }
    catch (reportingError) {
      queueMicrotask(() => { throw new AggregateError([failure, reportingError], "Worker 单步诊断故障报告失败"); });
    }
  } else queueMicrotask(() => { throw failure; });
}

export async function stepWorkerOnce(
  requests: WorkerRequestScope,
  requestId: number,
  currentGeneration: number,
  onDiagnostics?: WorkerStepDiagnostics,
): Promise<number> {
  const response = await requests.request({ type: "stepOnce", requestId, generation: currentGeneration }, "stepped");
  if (!Number.isSafeInteger(response.tick) || Number(response.tick) < 0) {
    throw new Error("Worker 单步响应的 tick 无效");
  }
  if (response.workerStepNs !== undefined) {
    if (!Number.isSafeInteger(response.workerStepNs) || Number(response.workerStepNs) < 0) {
      throw new Error("Worker 单步响应的 workerStepNs 无效");
    }
    if (onDiagnostics !== undefined) {
      try { onDiagnostics(Number(response.workerStepNs)); }
      catch (error) { reportStepDiagnosticsFailure(error); }
    }
  }
  return Number(response.tick);
}

export async function restoreWorkerSlot(
  requests: WorkerRequestScope,
  slot: unknown,
  requestId: number,
  currentGeneration: number,
  onCommitted?: () => void,
): Promise<Extract<HostUpdate, { type: "baseline" }> & { readonly nextGeneration: number; readonly publisherToken?: number; readonly controlAddress?: number; readonly publicationOrdinal?: string; readonly failure?: HostFailure }> {
  const response = await requests.request({
    type: "restore",
    requestId,
    generation: currentGeneration,
    slot,
  }, "restored");
  onCommitted?.();
  const nextGeneration = generation(response.nextGeneration, "Worker restore generation");
  if (nextGeneration <= currentGeneration) {
    throw new Error(`Worker restore generation 必须大于当前 generation ${currentGeneration}，实际收到 ${nextGeneration}`);
  }
  return {
    ...prepareBaselineUpdate(String(nextGeneration), response.snapshot, response.stockCatalog, response.companyCatalog, { civilDate: parseIsoDate(response.civilDate, "Worker restored.civilDate"), revision: null }, [], [], response.workingOrders, response.latestCheckpoint, response.intraday),
    nextGeneration,
    ...(response.failure === undefined ? {} : { failure: parseWorkerFailure(response.failure) }),
    ...(response.publisherToken === undefined ? {} : { publisherToken: publisherToken(response.publisherToken) }),
    ...(response.controlAddress === undefined ? {} : { controlAddress: publisherControlAddress(response.controlAddress) }),
    ...(response.publicationOrdinal === undefined ? {} : { publicationOrdinal: publicationOrdinal(response.publicationOrdinal) }),
  };
}

export async function refreshWorkerBaseline(requests: WorkerRequestScope, requestId: number, currentGeneration: number): Promise<Extract<HostUpdate, { type: "baseline" }>> {
  const response = await requests.request({ type: "refreshBaseline", requestId, generation: currentGeneration }, "refreshed");
  return prepareBaselineUpdate(String(currentGeneration), response.snapshot, response.stockCatalog, response.companyCatalog, { civilDate: parseIsoDate(response.civilDate, "Worker refreshed.civilDate"), revision: null }, [], [], response.workingOrders, response.latestCheckpoint, response.intraday);
}

export function workerPausePreferenceRequest(
  requestId: number,
  currentGeneration: number,
  preferences: PausePreferences,
): { readonly type: "setPausePreferences"; readonly requestId: number; readonly generation: number; readonly preferences: PausePreferences } {
  return { type: "setPausePreferences", requestId, generation: currentGeneration, preferences };
}

export interface WorkerE2EHost {
  stepOnceForE2E(onDiagnostics?: WorkerStepDiagnostics): Promise<number>;
  endCivilForE2E(): Promise<void>;
  authorityContractForE2E(): Promise<readonly unknown[]>;
  authorityContractExtensionForE2E(id: string): Promise<unknown>;
}

export function assertWorkerE2EStepAllowed(e2eBuild: boolean, injectedCapability: boolean): void {
  if (!e2eBuild) throw new Error("Worker 受控单步只允许在 E2E 构建中调用");
  if (!injectedCapability) throw new Error("Worker 受控单步 capability 未注入");
}

type WorkerHostOptions = {
  readonly lifecycleObserver?: (event: WasmLifecycleObservation) => void;
  readonly memoryAdmissionTicket?: WasmMemoryAdmissionTicket;
  readonly enableE2EStepping?: boolean;
  readonly e2eRuntimeGroups?: 2;
  readonly onSpawnFailure: (failure: HostFailure) => void;
  readonly onInitializationProgress?: (message: string) => void;
  readonly pageModule?: Promise<WebAssembly.Module>;
  readonly initialArchive?: InitialArchive | null;
} & WasmRuntimeOptions;

export async function createWorkerHost(
  setup: SessionSetup,
  seed: bigint,
  options: WorkerHostOptions,
): Promise<EngineHost & WorkerE2EHost & CompanyWriteCommands> {
  let pageModule: WebAssembly.Module | undefined;
  if (options?.pageModule !== undefined) {
    try {
      options.onInitializationProgress?.("正在加载行情引擎");
      pageModule = await options.pageModule;
    } catch (error) {
      // 下载失败发生在 Worker 创建前，此时还没有分配共享内存。
      options.memoryAdmissionTicket?.registerRelease(Promise.resolve({ kind: "not-allocated" }));
      throw new WasmHostInitializationError({ code: "WASM_MODULE_LOAD", where: "worker-host.initialize",
        message: `加载行情引擎失败：${error instanceof Error ? error.message : String(error)}` });
    }
  }
  return new Promise((resolve, reject) => {
    let resolveRelease: ((result: WasmFinalRelease) => void) | undefined;
    let rejectRelease: ((error: Error) => void) | undefined;
    let initialArchive: InitialArchive | null = null;
    let runtimeOptions: WasmRuntimeOptions;
    let e2eRuntimeGroups: 2 | undefined;
    try {
      const ticket = options !== null && typeof options === "object" ? options.memoryAdmissionTicket : undefined;
      if (ticket !== undefined) {
        const release = new Promise<WasmFinalRelease>((resolve, reject) => { resolveRelease = resolve; rejectRelease = reject; });
        // admission 先登记唯一 release，再创建 Worker 和 Memory。
        ticket.registerRelease(release);
      }
      if (options === null || typeof options !== "object" || typeof options.onSpawnFailure !== "function") throw new Error("WorkerHost 必须提供 onSpawnFailure callback");
      e2eRuntimeGroups = options.e2eRuntimeGroups;
      if (e2eRuntimeGroups !== undefined) {
        assertWorkerE2EStepAllowed(import.meta.env.MODE === "e2e", options.enableE2EStepping === true);
        if (e2eRuntimeGroups !== 2) throw new Error("Worker E2E runtime 组数只能为 2");
      }
      const override = options.runtimeOverride;
      if (override === false) throw new Error("WorkerHost 必须启用 runtime，不支持 runtimeOverride: false");
      const waitSettings = options.waitSettings;
      if (override === undefined && waitSettings !== undefined) throw new Error("waitSettings 必须与显式 runtimeOverride 一同提供");
      runtimeOptions = override === undefined ? parseWasmRuntimeOptions("") : { runtimeOverride: override, waitSettings };
      initialArchive = options.initialArchive ?? null;
    } catch (error) { resolveRelease?.({ kind: "not-allocated" }); reject(error); return; }
    const restoring = initialArchive !== null;
    const { lifecycleObserver, onSpawnFailure, onInitializationProgress, enableE2EStepping } = options;
    let controlClient: ReturnType<typeof createEngineControlClient>;
    try {
      controlClient = createEngineControlClient({ runtimeOverride: runtimeOptions.runtimeOverride === true,
        onLifecycleObservation: lifecycleObserver,
        onSpawnFailure(failure) { onSpawnFailure(parseWorkerFailure(failure)); },
        onFailurePending(failure) { beginFailurePending(failure); },
        onPublisherObserverFailure(generation, error) {
          if (generation === currentGeneration && generation === publisherGeneration && callback !== null) reportPublicationFailure(error);
        },
        onFailure(error) {
          const cause = error.cause;
          if (cause !== null && typeof cause === "object" && Object.hasOwn(cause, "code") && Object.hasOwn(cause, "where")) notifyFailure(parseWorkerFailure(cause), false, true);
          else notifyFailure({ code: "WASM_CONTROL_WORKER", where: "worker-host.control", message: error.message, cause: error }, false, true);
        },
      });
    } catch (error) { resolveRelease?.({ kind: "not-allocated" }); reject(error); return; }
    const worker: EngineBusinessPort = controlClient.enginePort;
    const requests = new WorkerRequestScope({
      addEventListener: (type, listener) => worker.addEventListener(type, listener),
      removeEventListener: (type, listener) => worker.removeEventListener(type, listener),
      postMessage(value) {
        const request = message(value);
        if (baselinePublisherToken === null
          || !controlClient.markPending(generation(request.generation, "Browser control generation"))) {
          // 开跑前还没有发布通道；此时引擎暂停，不存在需要优先抢占的 tick。
          worker.postMessage(value);
          return;
        }
        const markedGeneration = Number(request.generation);
        try { worker.postMessage({ ...request, controlHandle: baselinePublisherToken }); }
        catch (error) {
          if (!controlClient.unmarkPending(markedGeneration)) throw new AggregateError([error], "Browser control 发送失败且无法撤下待处理信号");
          throw error;
        }
      },
    });
    let ingressWorker: EngineBusinessPort | null = null;
    let ingressRequests: WorkerRequestScope | null = null;
    let ingressReady: Promise<unknown> | null = null;
    let ingressGeneration = 0;
    let restoringGeneration: number | null = null;
    const closeIngress = (error: Error) => {
      ingressRequests?.close(error);
      ingressRequests = null;
      ingressReady = null;
    };
    let callback: ((update: HostUpdate) => void | boolean) | null = null;
    let fatalCallback: ((failure: HostFailure) => void) | null = null;
    let cachedBaseline: Extract<HostUpdate, { type: "baseline" }> | null = null;
    let baselinePublisherToken: number | null = null;
    let baselineControlAddress: number | null = null;
    let publisherPort: EngineBusinessPort | null = null;
    let publisherMessageListener: ((event: MessageEvent<unknown>) => void) | null = null;
    let verificationPacketObserver: ((port: EngineBusinessPort, data: unknown) => void) | null = null;
    let stalePublisherPortRejects = 0;
    let publicationApplications = 0;
    let publisherTransport: Promise<EngineBusinessPort> | null = null;
    let publisherShutdown: Promise<void> | null = null;
    let publisherRequests: WorkerRequestScope | null = null;
    let publisherGeneration = 0;
    let publisherBinding: { generation: number; token: number; address: number; ready: Promise<void> } | null = null;
    let publisherRecovering = false;
    let publisherFailure: { generation: number; failure: HostFailure } | null = null;
    let acceptedPublicationOrdinal: string | null = null;
    let baselineFailure: HostFailure | null = null;
    let authorityTerminal: HostFailure | null = null;
    let verificationShutdownResponse: Readonly<Record<string, unknown>> | null = null;
    let verificationShutdownUnknown: Error | null = null;
    function requestActualShutdown(until: number): Promise<Readonly<Record<string, unknown>>> {
      if (verificationShutdownUnknown !== null) return Promise.reject(verificationShutdownUnknown);
      if (verificationShutdownResponse !== null) return Promise.resolve(verificationShutdownResponse);
      return requests.request({ type: "shutdown", requestId: requests.nextRequestId(), generation: currentGeneration, shutdownDeadline: timeOrigin() + until }, "shutdownCompleted", Math.max(1, until - monotonicNow()));
    }
    function observeAuthorityFailure(failure: HostFailure): void {
      if (authorityTerminal !== null) return;
      baselineFailure = failure;
      if (failure.recoverable === false) { authorityTerminal = failure; baselineEpoch += 1; }
      fatalCallback?.(failure);
    }
    function requireWritableAuthority(): void {
      if (authorityTerminal !== null) throw new Error(authorityTerminal.message, { cause: authorityTerminal });
    }
    const dayTimingListeners = new Set<(timing: SnapshotDayTiming) => void>();
  let baselineEpoch = 0;
    let deliveredGeneration: string | null = null;
    let initialized = false;
    let sessionRequested = false;
    let disposed = false;
    let closing = false;
    let closingCancellation: Error | null = null;
    let disposal: Promise<void> | undefined;
    let currentGeneration = 0;
    let npcDecisionDiagnostics = false;
    // W3 能力面：指标源能力与个人交割历史支持由 wasm host_capabilities 声明；
    // 未声明（旧 bindings）按明确不支持处理，不静默回退。
    let indicatorCapabilities: IndicatorCapabilities = { intradayAverage: false, macd: false, priceKdj: false, candleKdj: false };
    let personalTradeHistory = false;
    let newGameFeatures: NewGameFeatureSupport | undefined;
    let pendingFailure: HostFailure | null = null;
    let pendingDeadline: number | null = null;
    const deadline = new InitializationDeadline((phase) => {
      if (!initialized) notifyFailure({ code: "WASM_WORKER_INIT_TIMEOUT", where: "worker-host.initialize", message: `启动超时，最后一步为「${phase}」。请刷新页面重试。` });
    }, (message) => onInitializationProgress?.(message));

    const beginFailurePending = (failure: HostFailure) => {
      if (disposed || pendingFailure !== null) return;
      pendingFailure = failure;
      const until = monotonicNow() + WASM_SHUTDOWN_BUDGET_MS;
      pendingDeadline = until;
      if (!closing) {
        closing = true;
        const error = new Error(`${failure.code} @ ${failure.where}: ${failure.message}`, { cause: failure });
        closingCancellation = error;
        requests.beginClosing("shutdown", error);
        ingressRequests?.beginClosing("quiesceIngress", error);
        publisherRequests?.beginClosing("quiescePublisher", error);
      }
      controlClient.beginShutdown(until);
    };

    const notifyFailure = (failure: HostFailure, preserveVisibleBaseline = false, terminal = false) => {
      if (disposed || (pendingDeadline !== null && !terminal)) return;
      if (pendingDeadline !== null) {
        pendingFailure = failure;
        if (disposal !== undefined) return;
      }
      disposed = true;
      callback = null;
      if (!preserveVisibleBaseline) cachedBaseline = null;
      const reportFailure = fatalCallback;
      fatalCallback = null;
      const error = new Error(`${failure.code} @ ${failure.where}: ${failure.message}`, { cause: failure });
      const cleanupRequests: Promise<unknown>[] = [];
      let archiveShutdownFailure: ArchiveShutdownFailure | undefined;
      const until = pendingDeadline ?? monotonicNow() + WASM_SHUTDOWN_BUDGET_MS;
      if (currentGeneration > 0) {
        try {
          if (pendingDeadline === null) requests.beginClosing("shutdown", error);
          cleanupRequests.push(requestActualShutdown(until).then((response) => {
            archiveShutdownFailure = readArchiveShutdownFailure(response);
            const report = parseWasmSessionShutdown(response.report);
            lifecycleObserver?.({ type: "rustShutdown", report: structuredClone(report) });
            if (report.kind === "failure" && (report.completion === null || report.completion.joinedWorkers !== report.completion.ownedWorkers)) throw new Error(`Rust shutdown 失败：${report.primary.stage}: ${report.primary.detail}`, { cause: report });
          }));
        } catch (shutdownError) { cleanupRequests.push(Promise.reject(shutdownError)); }
      }
      if (ingressRequests !== null && ingressGeneration > 0) {
        try {
          if (pendingDeadline === null) ingressRequests.beginClosing("quiesceIngress", error);
          cleanupRequests.push(ingressRequests.request({ type: "quiesceIngress", requestId: ingressRequests.nextRequestId(), generation: ingressGeneration }, "ingressQuiescent", Math.max(1, until - monotonicNow())).then((response) => {
            if (Object.keys(response).sort().join(",") !== "generation,requestId,type") throw new Error("ingress quiescence ACK 字段无效");
          }));
        } catch (shutdownError) { cleanupRequests.push(Promise.reject(shutdownError)); }
      }
      cleanupRequests.push(quiescePublisher(until));
      deadline.dispose();
      try { controlClient.beginShutdown(until); }
      catch (error) { queueMicrotask(() => { throw new Error("请求 controlWorker 清理失败；release 保持 unknown", { cause: error }); }); }
      ingressWorker = null;
      const ownerRejected = new Promise<never>((_resolve, reject) => { void controlClient.release.then(undefined, reject); });
      const finishCleanup = () => {
        requests.close(error);
        closeIngress(error);
        detachPublisher(error);
        worker.removeEventListener("message", onMessage);
      };
      void Promise.race([Promise.allSettled(cleanupRequests), ownerRejected]).then((results) => {
        finishCleanup();
        const failed = results.filter((result): result is PromiseRejectedResult => result.status === "rejected");
        if (failed.length > 0) controlClient.abortShutdown(new AggregateError(failed.map((result) => result.reason), `${failure.code} @ ${failure.where}: ${failure.message}；故障关停缺少真实业务回复或 quiescence，release 保持 unknown`, { cause: failure }));
        else controlClient.completeShutdown();
        if (archiveShutdownFailure !== undefined) {
          const combined = { ...failure, cause: { primary: failure.cause, archiveFailure: archiveShutdownFailure } };
          pendingFailure = combined;
          if (reportFailure !== null) reportFailure(combined);
        }
      }, () => { finishCleanup(); });
      if (!initialized) {
        reject(new WasmHostInitializationError(failure));
        return;
      }
      if (reportFailure !== null) {
        try { reportFailure(failure); }
        catch (error) {
          // 消息入口会捕获同步异常；清理后的 callback 故障须独立交给全局错误处理。
          const report = new AggregateError([failure, error], "WorkerHost fatal callback 失败；全部本人资源已清理");
          queueMicrotask(() => { throw report; });
        }
      } else pendingFailure = failure;
    };

    const deliverLiveBaseline = (baseline: Extract<HostUpdate, { type: "baseline" }>): void => {
      deliveredGeneration = null;
      if (callback === null) return;
      try {
        if (callback(baseline) === false) throw new Error("Worker 消费者拒绝 baseline，会话已停止");
      } catch (error) {
        notifyFailure({ code: "WASM_WORKER_BASELINE_REJECTED", where: "worker-host.baseline", cause: error, message: error instanceof Error ? error.message : String(error) });
        throw error;
      }
      deliveredGeneration = baseline.generation;
    };

    function detachPublisher(error: Error): void {
      publisherRequests?.close(error);
      if (publisherMessageListener !== null) publisherPort?.removeEventListener("message", publisherMessageListener);
      publisherMessageListener = null;
      publisherPort = null;
      publisherTransport = null;
      publisherRequests = null;
      publisherBinding = null;
    }

    function registerPublisherPort(port: EngineBusinessPort): WorkerRequestScope {
      if (publisherPort === null) {
        publisherPort = port;
        publisherRequests = new WorkerRequestScope(port);
        publisherMessageListener = event => onPublisherMessage(event, port);
        port.addEventListener("message", publisherMessageListener);
      } else if (publisherPort !== port) throw new Error("Browser publisher 业务端口在实例内发生替换");
      if (publisherRequests === null) throw new Error("Browser publisher 请求通道未就绪");
      return publisherRequests;
    }

    let publisherLease = "0";
    function quiescePublisher(until: number, retainObserver = false): Promise<void> {
      return publisherShutdown ??= (async () => {
        const transport = publisherTransport;
        if (transport === null) return;
        // control owner 可已分配 Worker，但业务 bind 还没发送。必须拿到端口，
        // 请求未绑定的 Worker 退出，而非静默把它当成不存在。
        const scope = publisherRequests ?? registerPublisherPort(await transport);
        const response = await scope.request({
          type: "quiescePublisher", requestId: scope.nextRequestId(), generation: publisherGeneration, observerLease: publisherLease,
          ...(retainObserver ? { retainObserver: true } : {}),
        }, "publisherQuiescent", Math.max(1, until - monotonicNow()));
        if (Object.keys(response).sort().join(",") !== "generation,requestId,type") throw new Error("publisher quiescence ACK 字段无效");
      })();
    }

    function armPublisher(nextGeneration: number): Promise<void> {
      const token = baselinePublisherToken, address = baselineControlAddress;
      if (token === null || address === null || currentGeneration !== nextGeneration || deliveredGeneration !== String(nextGeneration)) {
        return Promise.reject(new Error("Browser publisher 只能在当前权威基线安装后绑定"));
      }
      if (publisherBinding?.generation === nextGeneration) {
        if (publisherBinding.token !== token || publisherBinding.address !== address) return Promise.reject(new Error("当前 generation 的 publisher token 发生替换"));
        return publisherBinding.ready;
      }
      publisherRecovering = false;
      const transport = controlClient.bindPublisher(nextGeneration, token, address);
      publisherTransport = transport;
      const ready = (async () => {
        const port = await transport;
        if (disposed || closing || currentGeneration !== nextGeneration || publisherBinding?.generation !== nextGeneration) return;
        const scope = registerPublisherPort(port);
        publisherGeneration = nextGeneration;
        const bound = await scope.request({ type: "bindPublisher", generation: nextGeneration, token, requestId: scope.nextRequestId() }, "publisherBound");
        publisherLease = publicationOrdinal(bound.observerLease);
      })();
      publisherBinding = { generation: nextGeneration, token, address, ready };
      return ready;
    }

    function reportPublicationFailure(error: unknown): void {
      if (disposed || closing || publisherFailure?.generation === currentGeneration) return;
      callback = null;
      const failure: HostFailure = {
        code: "WASM_WORKER_PUBLICATION",
        where: "worker-host.publisher",
        message: error instanceof Error ? error.message : String(error),
      };
      // 观察者出错不能向权威推进端请求暂停或关闭。
      publisherFailure = { generation: currentGeneration, failure };
      publisherRequests?.cancelGeneration(currentGeneration, new Error(failure.message));
      const listener = fatalCallback;
      fatalCallback = null;
      if (listener !== null) listener(failure);
    }

    const observerLease = new ObserverLease();
    async function synchronizePublication(
      nextGeneration: number,
      operation: "recoverPublisher" | "refreshBaseline" | "flushRuntimeSync",
      expectedResponse: "publisherRecovered" | "refreshed" | "runtimeSyncFlushed",
    ): Promise<void> {
      if (publisherRecovering) throw new Error("Browser publisher 基线刷新已在途");
      const token = baselinePublisherToken;
      if (token === null) throw new Error("Browser publisher 基线刷新通道无效");
      publisherRecovering = true;
      let scope: WorkerRequestScope | null = null;
      let capturedFailure: HostFailure | null = null;
      const stillCurrent = () => !disposed && !closing && restoringGeneration === null
        && currentGeneration === nextGeneration && publisherFailure?.generation !== nextGeneration
        && (scope === null || publisherGeneration === nextGeneration)
        && publisherRequests === scope && baselinePublisherToken === token;
      try {
        await publisherBinding?.ready;
        scope = publisherRequests;
        if (!stillCurrent()) throw new Error("Browser publisher 基线刷新请求属于已过期会话");
        await runObserverResync({
          lease: observerLease.replace(String(nextGeneration)),
          assertCurrent() {
            if (!stillCurrent()) throw new Error("Browser publisher 基线刷新响应属于已过期会话 generation");
          },
          async hold() {
            // pause ACK switches to hold only after in-flight deliveries can be applied and ACKed.
            if (scope !== null) {
              const paused = await scope.request({ type: "pausePublisher", requestId: scope.nextRequestId(), generation: nextGeneration, observerLease: publisherLease }, "publisherPaused");
              publisherLease = publicationOrdinal(paused.observerLease);
            }
          },
          floor: () => acceptedPublicationOrdinal,
          async capture(attempt) {
            const request = attempt === 0 ? operation : "recoverPublisher";
            const expected = attempt === 0 ? expectedResponse : "publisherRecovered";
            const response = await requests.request({ type: request, requestId: requests.nextRequestId(), generation: nextGeneration }, expected);
            const ordinal = publicationOrdinal(response.publicationOrdinal);
            capturedFailure = response.failure === undefined ? null : parseWorkerFailure(response.failure);
            if (publisherToken(response.publisherToken) !== token || publisherControlAddress(response.controlAddress) !== baselineControlAddress) throw new Error("Browser publisher 刷新响应属于不同输出通道");
            if (response.workingOrders === undefined) throw new Error("Browser publisher 刷新基线缺少同一游标的委托状态");
            const value = prepareBaselineUpdate(String(nextGeneration), response.snapshot, response.stockCatalog, response.companyCatalog,
              { civilDate: parseIsoDate(response.civilDate, `Worker ${expected}.civilDate`), revision: null },
              [], [], response.workingOrders, response.latestCheckpoint, response.intraday);
            return { ordinal, value };
          },
          async fence({ ordinal }) {
            if (scope === null) return true;
            const resumed = await scope.request({ type: "resumePublisher", requestId: scope.nextRequestId(), generation: nextGeneration, observerLease: publisherLease, ordinal }, "publisherResumed");
            if (typeof resumed.accepted !== "boolean") throw new Error("Browser publisher 恢复 ACK 字段无效");
            return resumed.accepted;
          },
          install({ ordinal, value: baseline }) {
            const continuation = operation === "flushRuntimeSync" && acceptedPublicationOrdinal === ordinal;
            const update = continuation ? { ...baseline, continuation: true as const } : baseline;
            if (callback !== null && callback(update) === false) throw new Error("Browser publisher 消费者拒绝刷新 baseline");
            if (operation !== "flushRuntimeSync") baselineEpoch += 1;
            cachedBaseline = baseline;
            baselineFailure = capturedFailure;
            if (baselineFailure !== null) observeAuthorityFailure(baselineFailure);
            acceptedPublicationOrdinal = ordinal;
            if (callback !== null) deliveredGeneration = baseline.generation;
          },
          async release() {
            publisherRecovering = false;
            await scope?.request({ type: "startPublisher", requestId: scope.nextRequestId(), generation: nextGeneration, observerLease: publisherLease }, "publisherStarted");
          },
        });
      } catch (error) {
        if (stillCurrent()) {
          publisherRecovering = false;
          reportPublicationFailure(error);
        }
        throw error;
      }
    }

    function onPublisherMessage(event: MessageEvent<unknown>, sourcePort: EngineBusinessPort): void {
      if (sourcePort !== publisherPort) { stalePublisherPortRejects += 1; return; }
      if (disposed || closing) return;
      try {
        const incoming = message(event.data);
        if (!["protocol", "barrierPaused", "publicationGap", "publicationFailure", "publisherObserverFailure"].includes(incoming.type)) return;
        const nextGeneration = generation(incoming.generation, "Worker publisher generation");
        if (nextGeneration !== currentGeneration || nextGeneration !== publisherGeneration || restoringGeneration !== null
          || deliveredGeneration !== String(nextGeneration) || callback === null) return;
        if (publicationOrdinal(incoming.observerLease) !== publisherLease) return;
        const lease = publisherLease;
        const port = publisherPort;
        if (incoming.type === "protocol") verificationPacketObserver?.(sourcePort, event.data);
        const acknowledge = (ordinal: string) => {
          if (closing || disposed || nextGeneration !== currentGeneration || port !== publisherPort) return;
          // 只释放观察者发送额度；权威推进端永远收不到 UI ACK。
          acceptedPublicationOrdinal = ordinal;
          port?.postMessage({ type: "ackPublisher", generation: nextGeneration, observerLease: lease, ordinal });
        };
        if (incoming.type === "publisherObserverFailure") {
          if (typeof incoming.message !== "string") throw new Error("Browser publisher 观察端错误字段无效");
          reportPublicationFailure(new Error(incoming.message));
        } else if (incoming.type === "publicationFailure") {
          const failure = parseWorkerFailure(incoming.failure);
          if (isRecoverableAuthorityFailure(failure, String(nextGeneration))) {
            const ordinal = publicationOrdinal(incoming.publicationOrdinal);
            if (!isNewObserverDelivery(ordinal, acceptedPublicationOrdinal)) return;
            observeAuthorityFailure(failure);
            acknowledge(ordinal);
          } else if (failure.recoverable === false && incoming.publicationOrdinal === undefined) {
            // 权威 terminal 只关闭业务写权限；仍可查询、换代恢复和正常 shutdown。
            observeAuthorityFailure(failure);
          } else throw new Error("发布故障不符合权威恢复合同");
        } else if (incoming.type === "publicationGap") {
          publicationOrdinal(incoming.oldestAfter);
          if (!publisherRecovering) void synchronizePublication(nextGeneration, "recoverPublisher", "publisherRecovered").catch(() => {
            // 当前会话错误由 synchronizePublication 报告；旧代错误不影响新代。
          });
        } else if (incoming.type === "protocol") {
          const ordinal = publicationOrdinal(incoming.publicationOrdinal);
          if (!isNewObserverDelivery(ordinal, acceptedPublicationOrdinal)) return;
          if (callback(createProtocolUpdate(String(nextGeneration), incoming.update, {
            civilDate: typeof incoming.civilDate === "string" ? incoming.civilDate : null,
            revision: typeof incoming.revision === "string" ? incoming.revision : null,
          })) === false) reportPublicationFailure(new Error("Browser publisher 消费者拒绝协议更新"));
          else { publicationApplications += 1; acknowledge(ordinal); }
        }
      } catch (error) { reportPublicationFailure(error); }
    }

    function waitForInitialization(): void {
      const ready = ingressReady;
      const boundGeneration = ingressGeneration;
      if (ready === null) return;
      const stillCurrent = () => !disposed && ready === ingressReady && boundGeneration === ingressGeneration;
      void ready.then(() => {
        if (!stillCurrent() || initialized || currentGeneration !== boundGeneration
          || cachedBaseline?.generation !== String(boundGeneration)) return;
        if (!deadline.complete()) return;
        initialized = true;
        resolve(host());
      }, (error: unknown) => {
        if (!stillCurrent() || error === closingCancellation) return;
        notifyFailure({ code: "WASM_INGRESS_BIND", where: "worker-host.ingress", cause: error, message: error instanceof Error ? error.message : String(error) });
      });
    }

    async function onMessage(event: MessageEvent<unknown>): Promise<void> {
      if (disposed) return;
      try {
        const incoming = message(event.data);
        if (closing && !["failure", "shutdownCompleted"].includes(incoming.type)) return;
        switch (incoming.type) {
          case "ingress": {
            await controlClient.configured;
            if (disposed || closing) return;
            if (Object.keys(incoming).sort().join(",") !== "generation,shared,token,type") throw new Error("Browser ingress 消息形状无效");
            const nextGeneration = generation(incoming.generation, "Browser ingress generation");
            if (!Number.isInteger(incoming.token) || typeof incoming.token !== "number" || incoming.token < 1 || incoming.token > 0xffffffff) throw new Error("Browser ingress token 必须是正 u32");
            if (incoming.shared !== true) throw new Error("Browser ingress 必须使用 shared memory");
            if (nextGeneration <= ingressGeneration) throw new Error("Browser ingress generation 必须严格推进");
            if (nextGeneration !== currentGeneration && !(currentGeneration === 0 && ingressGeneration === 0 && nextGeneration === 1)
              && !(ingressGeneration > 0 && restoringGeneration === currentGeneration && nextGeneration === currentGeneration + 1)) throw new Error("Browser ingress generation 没有当前会话或在途 restore 依据");
            closeIngress(new Error("Browser ingress generation 已过期，操作已取消"));
            ingressGeneration = nextGeneration;
            // readiness 包含控制端口换绑，防止完成回执之后的 shutdown 抢在 bind 之前。
            ingressReady = (async () => {
              const port = await controlClient.bindIngress(nextGeneration, Number(incoming.token));
              if (closing && closingCancellation !== null) throw closingCancellation;
              if (disposed || closing || ingressGeneration !== nextGeneration) throw new Error("Browser ingress 绑定属于已失效会话");
              const first = ingressWorker === null;
              if (first) ingressWorker = port;
              else if (ingressWorker !== port) throw new Error("Browser ingress business port 在实例内发生替换");
              if (ingressWorker === null) throw new Error("Browser ingress Worker 尚未初始化");
              if (ingressRequests === null || first) ingressRequests = new WorkerRequestScope(ingressWorker);
              return ingressRequests.request({ type: "bindIngress", shared: true, token: incoming.token,
                requestId: ingressRequests.nextRequestId(), generation: nextGeneration }, "ingressBound");
            })();
            waitForInitialization();
            return;
          }
          case "initializationProgress":
            deadline.advance("engine");
            return;
          case "ready":
            if (sessionRequested) return;
            sessionRequested = true;
            await controlClient.configured;
            if (disposed || closing) return;
            deadline.advance(restoring ? "archive" : "restore");
            worker.postMessage(restoring ? { type: "restoreInitial" } : { type: "create", seed });
            return;
          case "created":
            deadline.advance("baseline");
            currentGeneration = generation(incoming.generation, "Worker created generation");
            {
              const workerCapabilities = record(incoming.capabilities, "Worker capabilities");
              const indicators = workerCapabilities.indicatorCapabilities;
              // newGameFeatures 为新局功能声明；旧 bindings 不带该键（视为宿主未声明）。
              const capabilityKeys = Object.keys(workerCapabilities).length - (workerCapabilities.newGameFeatures === undefined ? 0 : 1);
              if (capabilityKeys !== 3 || typeof workerCapabilities.npcDecisionDiagnostics !== "boolean"
                || indicators === null || typeof indicators !== "object" || Array.isArray(indicators)
                || Object.keys(indicators as Record<string, unknown>).length !== 4
                || !["intradayAverage", "macd", "priceKdj", "candleKdj"].every((key) => typeof (indicators as Record<string, unknown>)[key] === "boolean")
                || typeof workerCapabilities.personalTradeHistory !== "boolean") {
                throw new Error("Worker capabilities 契约无效");
              }
              npcDecisionDiagnostics = workerCapabilities.npcDecisionDiagnostics;
              indicatorCapabilities = indicators as IndicatorCapabilities;
              personalTradeHistory = workerCapabilities.personalTradeHistory;
              newGameFeatures = workerCapabilities.newGameFeatures === undefined ? undefined : parseNewGameFeatureSupport(workerCapabilities.newGameFeatures, "Worker capabilities.newGameFeatures");
            }
            return;
          case "baseline": {
            const nextGeneration = generation(incoming.generation, "Worker baseline generation");
            if (nextGeneration < currentGeneration) return;
            if (incoming.workingOrders === undefined) throw new Error("Worker 基线缺少同一游标的委托状态");
            const next = prepareBaselineUpdate(String(nextGeneration), incoming.snapshot, incoming.stockCatalog, incoming.companyCatalog, {
              civilDate: parseIsoDate(incoming.civilDate, "Worker baseline.civilDate"), revision: null,
            }, [], [], incoming.workingOrders, incoming.latestCheckpoint, incoming.intraday);
            const nextPublisherToken = publisherToken(incoming.publisherToken);
            const nextControlAddress = publisherControlAddress(incoming.controlAddress);
            const nextPublicationOrdinal = publicationOrdinal(incoming.publicationOrdinal);
            const previousGeneration = currentGeneration;
            const generationAdvanced = nextGeneration > previousGeneration;
            currentGeneration = nextGeneration;
            if (generationAdvanced) authorityTerminal = null;
            if (deliveredGeneration === next.generation) {
              if (generationAdvanced) requests.cancelGeneration(previousGeneration, new Error("Worker 请求因 generation 前进已取消；请求属于已过期会话 generation（响应属于已过期 generation）"));
              return;
            }
            baselineEpoch += 1;
            cachedBaseline = next;
            baselineFailure = incoming.failure === undefined ? null : parseWorkerFailure(incoming.failure);
            acceptedPublicationOrdinal = nextPublicationOrdinal;
            baselinePublisherToken = nextPublisherToken;
            baselineControlAddress = nextControlAddress;
            if (!initialized) waitForInitialization();
            if (callback !== null && deliveredGeneration !== next.generation) {
              deliverLiveBaseline(next);
              if (baselineFailure !== null) observeAuthorityFailure(baselineFailure);
              await armPublisher(nextGeneration);
            }
            if (generationAdvanced) requests.cancelGeneration(previousGeneration, new Error("Worker 请求因 generation 前进已取消；请求属于已过期会话 generation（响应属于已过期 generation）"));
            return;
          }
          case "dayTimingChanged": {
            const eventGeneration = generation(incoming.generation, "Worker dayTimingChanged generation");
            if (eventGeneration !== currentGeneration) return;
            const timing = incoming.dayTiming as SnapshotDayTiming;
            for (const listener of dayTimingListeners) {
              listener(timing);
            }
            return;
          }
          case "protocol":
          case "protocolBatch":
            throw new Error("引擎控制端禁止投递发布消息，必须使用独立 publisher port");
          case "failure": {
            if (Object.hasOwn(incoming, "engineQuiescent")) {
              if (initialized || !(incoming.engineQuiescent === "initialization-failed" && currentGeneration === 0 || incoming.engineQuiescent === "initial-session-failed" && restoring)) throw new Error("engine initialization quiescence 阶段或字段无效");
              if (Object.hasOwn(incoming, "memoryAllocation")) {
                if (incoming.engineQuiescent !== "initialization-failed" || incoming.memoryAllocation !== "not-allocated" || currentGeneration !== 0) throw new Error("pre-Memory 分配证明阶段或字段无效");
              }
            } else if (Object.hasOwn(incoming, "memoryAllocation")) throw new Error("未分配证明必须伴随实际初始化关闭证明");
            const failure = parseWorkerFailure(incoming);
            notifyFailure(failure);
            return;
          }
          case "barrierPaused":
            generation(incoming.generation, "Worker barrier generation");
            return;
          default:
            return;
        }
      } catch (error) {
        if (error === closingCancellation) return;
        notifyFailure({
          code: "WASM_WORKER_TRANSPORT",
          where: "worker-host.message",
          message: error instanceof Error ? error.message : String(error),
        });
      }
    }

    try {
      worker.addEventListener("message", onMessage);
      void controlClient.release.then((result) => { resolveRelease?.(result); }, (error: unknown) => {
        if (rejectRelease !== undefined) rejectRelease(error instanceof Error ? error : new Error("controlWorker release 失败", { cause: error }));
      });
      controlClient.start();
      deadline.advance(pageModule === undefined ? "loading" : "worker");
      controlClient.sendInitialization({
        type: "init",
        ...(pageModule === undefined ? {} : { pageModule }),
        ...(initialArchive === null ? { setup } : { initialArchive }),
        ...(runtimeOptions.runtimeOverride === undefined ? {} : { runtimeOverride: runtimeOptions.runtimeOverride }),
        ...(runtimeOptions.waitSettings === undefined ? {} : { waitSettings: runtimeOptions.waitSettings }),
        ...(e2eRuntimeGroups === undefined ? {} : { e2eRuntimeGroups }),
      });
    } catch (error) {
      notifyFailure({ code: "WASM_WORKER_TRANSPORT", where: "worker-host.initialize", cause: error, message: error instanceof Error ? error.message : String(error) });
    }

    async function currentResult<T>(read: () => Promise<T>): Promise<T> {
      const requestedGeneration = currentGeneration;
      const scope = requests;
      const result = await read();
      if (disposed || closing || currentGeneration !== requestedGeneration || requests !== scope) throw new Error("Worker 响应属于已过期或已销毁 generation");
      return result;
    }

    async function control(type: string, successType: string, payload: Record<string, unknown> = {}): Promise<void> {
      if (type !== "stop") requireWritableAuthority();
      const requestedGeneration = currentGeneration;
      await requests.request({ type, ...payload, requestId: requests.nextRequestId(), generation: requestedGeneration }, successType);
      if (disposed || closing || currentGeneration !== requestedGeneration) throw new Error(`Worker ${type} 响应属于已过期 generation`);
    }

    async function archiveFence(initialization?: "begin" | "commit") {
      const generation = currentGeneration;
      if (disposed || closing || restoringGeneration !== null) throw new Error("快速槽围栏需要当前 Browser 会话");
      await requests.request({
        type: "archiveFence", requestId: requests.nextRequestId(), generation,
        ...(initialization === undefined ? {} : { initialization }),
      }, "archiveFenced");
      if (disposed || closing || currentGeneration !== generation) throw new Error("快速槽围栏属于已过期会话");
    }

    function host(): EngineHost & WorkerE2EHost & CompanyWriteCommands {
      return {
        subscribeRightsOffering: createRightsSubscription(async (eventId, requestedShares) => {
          requireWritableAuthority();
          if (disposed || closing || pendingFailure !== null || cachedBaseline === null || restoringGeneration !== null || ingressGeneration !== currentGeneration) throw new Error("Worker 公司写命令需要健康的当前会话基线");
          const requestedGeneration = currentGeneration, requestedEpoch = baselineEpoch;
          const stale = () => disposed || closing || pendingFailure !== null || currentGeneration !== requestedGeneration || baselineEpoch !== requestedEpoch || restoringGeneration !== null || ingressGeneration !== requestedGeneration;
          let response;
          try {
            response = await requests.request({ type: "subscribeRightsOffering", event_id: eventId, requested_shares: requestedShares, requestId: requests.nextRequestId(), generation: requestedGeneration }, "rightsSubscriptionAcknowledged");
          } catch (error) {
            if (stale()) throw new Error("Worker 配股认购拒绝属于已过期或已销毁会话 generation", { cause: error });
            checkRightsSubscriptionFailure(error, eventId, "0");
            throw error;
          }
          if (stale()) throw new Error("Worker 配股认购确认属于已过期或已销毁会话 generation");
          return response.result;
        }),
        ...createCompanyWriteCommands(async command => {
          requireWritableAuthority();
          if (disposed || closing || pendingFailure !== null || cachedBaseline === null || restoringGeneration !== null || ingressGeneration !== currentGeneration) throw new Error("Worker 公司写命令需要健康的当前会话基线");
          const requestedGeneration = currentGeneration, requestedEpoch = baselineEpoch;
          const stale = () => disposed || closing || pendingFailure !== null || currentGeneration !== requestedGeneration || baselineEpoch !== requestedEpoch || restoringGeneration !== null || ingressGeneration !== requestedGeneration;
          const route = {
            ProposePlayerCompanyAction: { type: "proposePlayerCompanyAction", success: "playerCompanyActionAcknowledged" },
            EnqueueReportCorrection: { type: "enqueueReportCorrection", success: "reportCorrectionEnqueueAcknowledged" },
            CancelReportCorrection: { type: "cancelReportCorrection", success: "reportCorrectionCancelAcknowledged" },
          }[command.kind];
          const { kind: _kind, ...payload } = command;
          let response;
          try {
            response = await requests.request({ type: route.type, ...payload, requestId: requests.nextRequestId(), generation: requestedGeneration }, route.success);
          } catch (error) {
            if (stale()) throw new Error("Worker 公司写命令拒绝属于已过期或已销毁会话 generation", { cause: error });
            throw error;
          }
          if (stale()) throw new Error("Worker 公司写命令确认属于已过期或已销毁会话 generation");
          return response.result;
        }, () => { if (disposed || closing || pendingFailure !== null || cachedBaseline === null || restoringGeneration !== null || ingressGeneration !== currentGeneration) throw new Error("Worker 公司写命令需要健康的当前会话目录"); return cachedBaseline.catalogResolver; }, "0"),
        ...createCompanyReadQueries(async query => {
          if (disposed || closing || pendingFailure !== null || cachedBaseline === null) throw new Error("Worker 公司查询需要健康的当前会话基线");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const response = await requests.request({ type: "companyReadQuery", requestId: requests.nextRequestId(), generation: queryGeneration, query }, "companyReadQuery");
          if (disposed || closing || pendingFailure !== null || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 公司查询响应属于已过期会话 generation");
          return response.result;
        }, () => { if (cachedBaseline === null) throw new Error("Worker 公司查询需要当前目录"); return cachedBaseline.catalogResolver; }, "0"),
        capabilities: {
          deliveryModes: [],
          targetUiHz: UI_TARGET_HZ,
          sharedMemory: true,
          reconnect: false,
          publicCompanyReports: true,
          npcDecisionDiagnostics,
          indicatorCapabilities,
          personalTradeHistory,
          get newGameFeatures() { return newGameFeatures; },
        },
        async start(onUpdate, onFatalError) {
          if (disposed || closing) throw new Error("WASM Worker 已被销毁或正在关闭");
          if (pendingFailure !== null) throw new Error(`${pendingFailure.code}: ${pendingFailure.message}`);
          if (publisherFailure?.generation === currentGeneration) throw new Error(`${publisherFailure.failure.code}: ${publisherFailure.failure.message}`);
          callback = onUpdate;
          fatalCallback = onFatalError ?? null;
          if (cachedBaseline !== null && deliveredGeneration !== cachedBaseline.generation) {
            if (callback(cachedBaseline) === false) {
              callback = null;
              throw new Error("Worker 消费者拒绝 cached baseline，未启动 Worker loop");
            }
            deliveredGeneration = cachedBaseline.generation;
          }
          if (baselineFailure !== null) {
            fatalCallback?.(baselineFailure);
            if (!baselineFailure.recoverable) throw new Error(baselineFailure.message, { cause: baselineFailure });
          }
          await armPublisher(currentGeneration);
          if (disposed || closing) throw new Error("WASM publisher 在开跑前已关闭");
          if (publisherFailure?.generation === currentGeneration) throw new Error(`${publisherFailure.failure.code}: ${publisherFailure.failure.message}`);
          await control("start", "started");
        },
        async stop() {
          await control("stop", "stopped");
        },
        dispose() {
          if (disposal !== undefined) return disposal;
          if (disposed) { disposal = Promise.resolve(); return disposal; }
          if (pendingDeadline !== null) {
            disposal = controlClient.release.then(
              () => { const failure = pendingFailure!; throw new Error(`${failure.code} @ ${failure.where}: ${failure.message}`, { cause: failure }); },
              (error: unknown) => { const failure = pendingFailure!; throw new AggregateError([error], `${failure.code} @ ${failure.where}: ${failure.message}`, { cause: failure }); },
            );
            return disposal;
          }
          closing = true;
          callback = null; fatalCallback = null;
          const cancellation = new Error("WASM Worker 已被销毁或正在关闭，业务操作已取消");
          closingCancellation = cancellation;
          requests.beginClosing("shutdown", cancellation);
          ingressRequests?.beginClosing("quiesceIngress", cancellation);
          publisherRequests?.beginClosing("quiescePublisher", cancellation);
          const until = monotonicNow() + WASM_SHUTDOWN_BUDGET_MS;
          disposal = (async () => {
            let observedReport: WasmSessionShutdown | undefined;
            let archiveFailure: ArchiveShutdownFailure | undefined;
            let memoryReleased = false;
            try {
              controlClient.beginShutdown(until);
              const rustReply = requestActualShutdown(until)
                .then((response) => {
                  archiveFailure = readArchiveShutdownFailure(response);
                  const report = parseWasmSessionShutdown(response.report);
                  observedReport = report;
                  lifecycleObserver?.({ type: "rustShutdown", report: structuredClone(report) });
                  return report;
                });
              const ingressQuiescent = ingressRequests === null || ingressWorker === null ? Promise.resolve() : (() => {
                const scope = ingressRequests;
                return scope.request({ type: "quiesceIngress", requestId: scope.nextRequestId(), generation: ingressGeneration }, "ingressQuiescent", Math.max(1, until - monotonicNow()))
                  .then((response) => {
                    if (Object.keys(response).sort().join(",") !== "generation,requestId,type") throw new Error("ingress quiescence ACK 字段无效");
                  });
              })();
              // terminal unknown 可先于另一业务端回复；立即传播拒绝，成功仍须等 typed 双门。
              const releaseRejected = new Promise<never>((_resolve, reject) => {
                void controlClient.release.then(undefined, reject);
              });
              const [report] = await Promise.race([Promise.all([rustReply, ingressQuiescent, quiescePublisher(until)]), releaseRejected]);
              if (report.kind === "failure" && (report.completion === null || report.completion.joinedWorkers !== report.completion.ownedWorkers)) throw new Error(`Rust shutdown 失败：${report.primary.stage}: ${report.primary.detail}`, { cause: report });
              controlClient.completeShutdown();
              const remaining = Math.max(1, until - monotonicNow());
              let cancelReleaseDeadline: (() => void) | undefined;
              const release = await Promise.race([
                controlClient.release,
                new Promise<never>((_resolve, reject) => {
                  cancelReleaseDeadline = scheduleDeadline(remaining, () => reject(new Error("controlWorker terminal release 在共享关停期限内未到达；资源归属未知")));
                }),
              ]).finally(() => cancelReleaseDeadline?.());
              controlClient.terminateAfterRelease();
              if (release.kind !== "released" && release.kind !== "not-allocated") throw new Error("controlWorker release kind 无效");
              memoryReleased = true;
              if (archiveFailure !== undefined) throw new Error(`WASM 归档未耐久，但 owner 已消费且整组 Memory 已释放：${archiveFailure.message}`, { cause: { archiveFailure, shutdownReport: report, release, ownerConsumed: true, memoryReusable: true } });
              if (report.kind === "failure") throw new Error(`Rust shutdown 失败：${report.primary.stage}: ${report.primary.detail}`, { cause: report });
            } catch (error) {
              // 业务未耐久不能把已证明的终态 release 再降级成 unknown。
              if (memoryReleased) throw error;
              const transport = pendingFailure !== null && !(error instanceof Error && error.cause === pendingFailure)
                ? new AggregateError([error], `${pendingFailure.code} @ ${pendingFailure.where}: ${pendingFailure.message}`, { cause: pendingFailure }) : error;
              const primary = observedReport !== undefined && !(transport instanceof Error && transport.cause === observedReport)
                ? new AggregateError([transport], "WASM shutdown 已有 Rust 结果但整组停止失败", { cause: { shutdownReport: observedReport, transport } }) : transport;
              controlClient.abortShutdown(primary instanceof Error ? primary : new Error("WASM shutdown 失败", { cause: primary }));
              try { controlClient.beginShutdown(until); }
              catch (cleanupError) { throw new AggregateError([primary, cleanupError], "WASM shutdown 失败且 controlWorker 清理命令无法投递；release unknown", { cause: { primary, cleanupError, quiescence: "unknown", memoryReusable: false } }); }
              const releaseError = await controlClient.release.then(() => undefined, (failure: unknown) => failure);
              if (releaseError !== undefined) throw new AggregateError([primary, releaseError], "WASM shutdown 失败且最终释放事实未知", { cause: { primary, release: releaseError, quiescence: "unknown", memoryReusable: false } });
              throw primary;
            } finally {
              disposed = true;
              requests.close(cancellation); closeIngress(cancellation); detachPublisher(cancellation);
              cachedBaseline = null;
              deadline.dispose();
              worker.removeEventListener("message", onMessage);
              ingressWorker = null;
            }
          })();
          return disposal;
        },
        async setSpeed(multiplier) {
          assertValidSpeedMultiplier(multiplier);
          await control("setSpeed", "speedSet", { speed: multiplier });
        },
        async setPausePreferences(preferences: PausePreferences) {
          await control("setPausePreferences", "pausePreferencesSet", { preferences });
        },
        async setNextDayTickTiming(timing: DayTickTiming): Promise<SnapshotDayTiming & { readonly persisted_to_save?: boolean }> {
          if (disposed || closing || pendingFailure !== null) throw new Error("Worker 会话不可用，无法切换步长");
          const requestGeneration = currentGeneration;
          const response = await requests.request(
            { type: "setNextDayTickTiming", requestId: requests.nextRequestId(), generation: requestGeneration, timing },
            "nextDayTickTimingSet",
          );
          if (disposed || closing || currentGeneration !== requestGeneration) throw new Error("Worker 步长切换响应属于已过期会话 generation");
          return (response as unknown as { readonly dayTiming: SnapshotDayTiming & { readonly persisted_to_save?: boolean } }).dayTiming;
        },
        onDayTimingChanged(listener: (timing: SnapshotDayTiming) => void): () => void {
          dayTimingListeners.add(listener);
          return () => { dayTimingListeners.delete(listener); };
        },
        async readSpeedMetrics() {
          return currentResult(() => readWorkerSpeedMetrics(requests, requests.nextRequestId(), currentGeneration));
        },
        async playerWorkingOrders() {
          if (cachedBaseline === null) throw new Error("Worker 基线尚未就绪，不能查询玩家活动委托");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const orders = await readWorkerPlayerWorkingOrders(requests, requests.nextRequestId(), queryGeneration, (() => { if (cachedBaseline === null) throw new Error("Worker 活动委托需要 baseline"); return cachedBaseline.catalogResolver; })());
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 玩家活动委托响应属于已过期会话 generation");
          return orders;
        },
        async queryStockHistory(code: StockCode): Promise<HistoricalStockData> {
          if (cachedBaseline === null) throw new Error("Worker 基线尚未就绪，不能查询股票历史");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const data = await readWorkerStockHistory(requests, requests.nextRequestId(), queryGeneration, code, cachedBaseline.catalogResolver);
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 股票历史响应属于已过期会话 generation");
          return data;
        },
        async initialAllocation() {
          if (cachedBaseline === null) throw new Error("Worker 基线尚未就绪，不能查询初始分配");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const response = await requests.request({ type: "initialAllocation", requestId: requests.nextRequestId(), generation: queryGeneration }, "initialAllocation");
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 初始分配响应属于已过期会话 generation");
          return parseInitialAllocation(response.data, cachedBaseline.stockCatalog.map(stock => stock.code), cachedBaseline.catalogResolver);
        },
        async marketMonitor() {
          if (cachedBaseline === null) throw new Error("Worker 基线尚未就绪，不能查询市场监控");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const response = await requests.request({ type: "marketMonitor", requestId: requests.nextRequestId(), generation: queryGeneration }, "marketMonitor");
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 市场监控响应属于已过期会话 generation");
          return parseMarketMonitor(response.data, cachedBaseline.catalogResolver);
        },
        async npcDecisionTrace(account: number): Promise<readonly NpcDecisionTraceRecord[]> {
          if (!npcDecisionDiagnostics) throw new Error("当前 WASM 后端未协商启用 NPC 决策诊断");
          if (!Number.isSafeInteger(account) || account < 0) throw new Error("NPC 账户 ID 必须是非负安全整数");
          if (cachedBaseline === null) throw new Error("Worker NPC诊断需要baseline");
          const identity = cachedBaseline.catalogResolver;
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const response = await requests.request({ type: "npcDecisionTrace", requestId: requests.nextRequestId(), generation: queryGeneration, account }, "npcDecisionTrace");
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker NPC诊断响应属于过期generation");
          return parseNpcDecisionTrace(response.records, identity);
        },
        async calculateIndicators(input: IndicatorInput): Promise<IndicatorResults> {
          return currentResult(() => requestWorkerIndicators(requests, requests.nextRequestId(), currentGeneration, input));
        },
        async queryMarketHistory(request: MarketHistoryRequest): Promise<MarketHistoryPage> {
          if (cachedBaseline === null) throw new Error("Worker 基线尚未就绪，不能查询保留历史");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const page = await requestWorkerMarketHistory(requests, requests.nextRequestId(), queryGeneration, request, cachedBaseline.catalogResolver);
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 保留历史响应属于已过期会话 generation");
          return page;
        },
        async queryCurrentMinuteHistory(request: CurrentMinuteHistoryRequest): Promise<CurrentMinuteHistoryResponse> {
          if (cachedBaseline === null) throw new Error("Worker 基线尚未就绪，不能查询当日分钟K");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const response = await requestWorkerCurrentMinuteHistory(requests, requests.nextRequestId(), queryGeneration, request, cachedBaseline.catalogResolver);
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 当日分钟K响应属于已过期会话 generation");
          return response;
        },
        async queryPersonalTradeHistory(request: PersonalTradeHistoryRequest): Promise<PersonalTradeHistoryPage> {
          if (cachedBaseline === null) throw new Error("Worker 基线尚未就绪，不能查询本人交割历史");
          if (!personalTradeHistory) throw new Error("当前 WASM bindings 不支持本人交割历史查询，请重建 bindings");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const page = await requestWorkerPersonalTradeHistory(requests, requests.nextRequestId(), queryGeneration, request, cachedBaseline.catalogResolver);
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 本人交割历史响应属于已过期会话 generation");
          return page;
        },
        async queryPersonalTradeConfirmations(beforeReceipt?: string | null): Promise<readonly PersonalTradeConfirmation[]> {
          if (cachedBaseline === null) throw new Error("Worker 基线尚未就绪，不能查询本人交割单");
          if (!personalTradeHistory) throw new Error("当前 WASM bindings 不支持本人交割单查询，请重建 bindings");
          const queryGeneration = currentGeneration;
          const queryEpoch = baselineEpoch;
          const rows = await requestWorkerPersonalTradeConfirmations(requests, requests.nextRequestId(), queryGeneration, beforeReceipt ?? null, cachedBaseline.catalogResolver);
          if (disposed || closing || currentGeneration !== queryGeneration || baselineEpoch !== queryEpoch) throw new Error("Worker 本人交割单响应属于已过期会话 generation");
          return rows;
        },
        async calculateIntradayAverage(input: IntradayAverageInput): Promise<IntradayAverageResult | null> {
          if (!indicatorCapabilities.intradayAverage) throw new Error("当前 WASM bindings 不支持 Rust 分时均价计算，请重建 bindings");
          return currentResult(() => requestWorkerIntradayAverage(requests, requests.nextRequestId(), currentGeneration, input));
        },
        async calculateIntradayAverageCurve(input: IntradayAverageCurveInput): Promise<readonly (IntradayAverageResult | null)[]> {
          if (!indicatorCapabilities.intradayAverage) throw new Error("当前 WASM bindings 不支持 Rust 分时均价曲线计算，请重建 bindings");
          return currentResult(() => requestWorkerIntradayAverageCurve(requests, requests.nextRequestId(), currentGeneration, input));
        },
        async authorityContractExtensionForE2E(id: string) {
          assertWorkerE2EStepAllowed(import.meta.env.DEV && import.meta.env.MODE === "e2e", enableE2EStepping === true);
          if (disposed || closing || restoringGeneration !== null || verificationShutdownResponse !== null || verificationShutdownUnknown !== null) throw new Error("扩展必须使用全新有效隔离owner");
          await control("stop", "stopped");
          if (id === "disconnect-resync-stale") {
            if (cachedBaseline === null) throw new Error("真实断线合同缺少初始基线");
            const previousCallback = callback;
            callback = update => previousCallback?.(update);
            try {
            deliverLiveBaseline(cachedBaseline);
            await armPublisher(currentGeneration);
            const oldPort = publisherPort;
            const oldListener = publisherMessageListener;
            const oldLease = publisherLease;
            if (oldPort === null || oldListener === null) throw new Error("真实断线缺少已绑定publisher端口");
            let packetTimer: ReturnType<typeof setTimeout> | undefined;
            const packet = new Promise<unknown>((resolve, rejectPacket) => {
              verificationPacketObserver = (port, data) => { if (port === oldPort) resolve(data); };
              packetTimer = setTimeout(() => rejectPacket(new Error("实际publisher未送达受控step包")), 2_000);
            });
            let oldPacket: unknown;
            try {
              const stepped = stepWorkerOnce(requests, requests.nextRequestId(), currentGeneration);
              [oldPacket] = await Promise.all([packet, stepped]);
            } finally {
              verificationPacketObserver = null;
              if (packetTimer !== undefined) clearTimeout(packetTimer);
            }
            await quiescePublisher(monotonicNow() + WASM_SHUTDOWN_BUDGET_MS, true);
            detachPublisher(new Error("验证：关闭实际旧publisher端口"));
            oldPort.close();
            publisherShutdown = null;
            await armPublisher(currentGeneration);
            await synchronizePublication(currentGeneration, "refreshBaseline", "refreshed");
            if (publisherPort === null || publisherPort === oldPort || publisherLease === oldLease) throw new Error("断线未建立新的实际port和lease");
            const before = { ordinal: acceptedPublicationOrdinal, applications: publicationApplications, stale: stalePublisherPortRejects };
            oldListener(new MessageEvent("message", { data: oldPacket }));
            const rejected = stalePublisherPortRejects === before.stale + 1 && acceptedPublicationOrdinal === before.ordinal && publicationApplications === before.applications;
            if (!rejected) throw new Error("旧真实packet经旧handler重放被新观察流接受");
            return { transportStageRequired: id, clientEvidence: { channelDetached: true, channelRebound: true, stalePacketRejected: rejected,
              oldLease, newLease: publisherLease, installedOrdinal: acceptedPublicationOrdinal, packet: oldPacket }, assertions: { actualTransportReconnect: true } };
            } finally { callback = previousCallback; }
          }
          await quiescePublisher(monotonicNow() + WASM_SHUTDOWN_BUDGET_MS, true);
          const requestedGeneration = currentGeneration;
          restoringGeneration = requestedGeneration;
          try {
            const response = await requests.request({ type: "authorityContractExtension", requestId: requests.nextRequestId(), generation: requestedGeneration, id }, "authorityContractExtensionCompleted", 10_000);
            if (disposed || closing || currentGeneration !== requestedGeneration || response.id !== id) throw new Error("扩展响应属于过期owner或场景");
            return acceptAuthorityExtensionResult(response, requestedGeneration, (next, owner) => {
              currentGeneration = next;
              cachedBaseline = null; deliveredGeneration = null;
              if (owner.kind === "consumed") {
                verificationShutdownResponse = { type: "shutdownCompleted", requestId: response.requestId, generation: next, report: owner.report, ...(owner.archiveFailure === undefined ? {} : { archiveFailure: owner.archiveFailure }) };
                // 此处仅保存实际 Rust 消费结果；dispose 仍需 ingress/publisher 和 control release 双门。
                authorityTerminal = { code: "E2E_OWNER_CONSUMED", where: "worker-host.authority-extension", message: "验证已消费实际owner", recoverable: false };
              } else if (owner.kind === "quiescence-unknown") {
                verificationShutdownUnknown = new Error(owner.message, { cause: { kind: "quiescence-unknown", ownerConsumed: false, memoryReusable: false } });
                authorityTerminal = { code: "E2E_OWNER_QUIESCENCE_UNKNOWN", where: "worker-host.authority-extension", message: owner.message, recoverable: false };
              }
            });
          } finally { restoringGeneration = null; }
        },
        async authorityContractForE2E() {
          assertWorkerE2EStepAllowed(import.meta.env.MODE === "e2e", enableE2EStepping === true);
          if (disposed || closing || restoringGeneration !== null) throw new Error("合同验收需要有效的隔离会话");
          await control("stop", "stopped");
          // 先结束真实发布 Worker 的等待及线程副实例，再由验证脚本独占 Outbound。
          await quiescePublisher(monotonicNow() + 2000, true);
          const requestedGeneration = currentGeneration;
          restoringGeneration = requestedGeneration;
          try {
            const result = await requests.request({ type: "authorityContract", requestId: requests.nextRequestId(), generation: requestedGeneration }, "authorityContractCompleted", 10_000);
            if (disposed || closing || requestedGeneration !== currentGeneration) throw new Error("会话合同轨迹响应失效");
            return await acceptAuthorityContractResult(result, requestedGeneration, nextGeneration => {
              currentGeneration = nextGeneration;
              cachedBaseline = null;
              deliveredGeneration = null;
            }, async () => {
              if (ingressGeneration !== currentGeneration || ingressReady === null) throw new Error("合同验收缺少实际新代 ingress");
              await ingressReady;
            });
          } finally { restoringGeneration = null; }
        },
        async stepOnceForE2E(onDiagnostics?: WorkerStepDiagnostics) {
          requireWritableAuthority();
          assertWorkerE2EStepAllowed(import.meta.env.MODE === "e2e", enableE2EStepping === true);
          return currentResult(() => stepWorkerOnce(requests, requests.nextRequestId(), currentGeneration, onDiagnostics));
        },
        async endCivilForE2E() {
          requireWritableAuthority();
          assertWorkerE2EStepAllowed(import.meta.env.MODE === "e2e", enableE2EStepping === true);
          const requestedGeneration = currentGeneration;
          await requests.request({ type: "endCivilDay", requestId: requests.nextRequestId(), generation: requestedGeneration }, "civilDayEnded");
          if (disposed || closing || currentGeneration !== requestedGeneration) throw new Error("Worker 日界响应属于已过期或已销毁 generation");
        },
        async submitIntent(intent) {
          requireWritableAuthority();
          if (disposed || closing) throw new Error("Worker会话已关闭，写请求未入队");
          const baseline = cachedBaseline;
          if (baseline === null) throw new Error("Worker intent需要已安装的权威baseline");
          const requestedGeneration = currentGeneration;
          if (baseline.generation !== String(requestedGeneration)) throw new Error("Worker intent的baseline generation已过期");
          // 同步捕获目录与 generation，翻译必须先于 pending、等待与发送。
          const wiredIntent = wireIntentOf(intent, baseline.catalogResolver);
          const ready = ingressReady;
          const scope = ingressRequests;
          if (ready === null) throw new Error("Browser 共享 ingress 尚未就绪，请重建 WASM bindings");
          await ready;
          if (disposed || closing || ready !== ingressReady || scope !== ingressRequests || requestedGeneration !== currentGeneration || requestedGeneration !== ingressGeneration) throw new Error("Browser ingress 请求属于已过期 generation");
          if (scope === null) throw new Error("Browser ingress 已关闭");
          await scope.request({ type: "enqueue", requestId: scope.nextRequestId(), generation: requestedGeneration, intent: wiredIntent }, "enqueued");
          if (disposed || closing || ready !== ingressReady || scope !== ingressRequests || requestedGeneration !== currentGeneration || requestedGeneration !== ingressGeneration) throw new Error("Browser ingress 入队确认属于已过期或已销毁 generation，请核对权威委托状态，勿重复提交");
        },
        snapshot() {
          if (cachedBaseline === null) throw new Error("快照尚未就绪");
          return cachedBaseline.snapshot;
        },
        tick() {
          if (cachedBaseline === null) throw new Error("快照尚未就绪");
          return cachedBaseline.snapshot.tick;
        },
        day() {
          if (cachedBaseline === null) throw new Error("快照尚未就绪");
          return cachedBaseline.snapshot.day;
        },
        async civilDate() {
          const requestedGeneration = currentGeneration;
          const response = await requests.request({ type: "civilDate", requestId: requests.nextRequestId(), generation: requestedGeneration }, "civilDate");
          if (disposed || closing || currentGeneration !== requestedGeneration) throw new Error("Worker 响应属于已过期或已销毁 generation");
          if (typeof response.date !== "string") throw new Error("Worker 返回的自然日无效");
          return response.date;
        },
        async endCivilDay() {
          requireWritableAuthority();
          const requestedGeneration = currentGeneration;
          await requests.request({ type: "endCivilDay", requestId: requests.nextRequestId(), generation: requestedGeneration }, "civilDayEnded");
          if (disposed || closing || currentGeneration !== requestedGeneration) throw new Error("Worker 响应属于已过期或已销毁 generation");
        },
        beginInitialization: () => archiveFence("begin"),
        commitInitialization: () => archiveFence("commit"),
        waitCheckpointIdle: () => archiveFence(),
        async save(candidate?: { readonly seq: number; readonly settledDate: string }): Promise<unknown> {
          const queryGeneration = currentGeneration;
          // 默认大档浏览器日终候选实测需约 15 秒；仅保存使用独立的 60 秒上限。
          const response = await requests.request(candidate === undefined
            ? { type: "save", requestId: requests.nextRequestId(), generation: queryGeneration }
            : { type: "save", requestId: requests.nextRequestId(), generation: queryGeneration, candidate }, "saved", 60_000);
          if (disposed || closing || currentGeneration !== queryGeneration) throw new Error("Worker 存档响应属于已过期会话 generation");
          return response.slot;
        },
        async flushRuntimeSync() {
          if (disposed || closing || pendingFailure !== null || restoringGeneration !== null) throw new Error("Worker runtime 刷新需要健康的当前会话");
          await synchronizePublication(currentGeneration, "flushRuntimeSync", "runtimeSyncFlushed");
        },
        async refreshBaseline() {
          if (disposed || closing || restoringGeneration !== null) throw new Error("Worker 基线刷新需要当前会话");
          await synchronizePublication(currentGeneration, "refreshBaseline", "refreshed");
        },
        async load(slot, onRestored) {
          if (closing || disposed) throw new Error("WASM Worker 正在关闭，拒绝 restore");
          const parsedSlot = parseSaveSlot(slot);
          const requestedGeneration = currentGeneration;
          if (restoringGeneration !== null) throw new Error("Worker restore 已在途");
          restoringGeneration = requestedGeneration;
          let restoreCommitted = false;
          let restored: Awaited<ReturnType<typeof restoreWorkerSlot>>;
          try {
            restored = await restoreWorkerSlot(requests, parsedSlot, requests.nextRequestId(), requestedGeneration, () => { restoreCommitted = true; });
            publisherToken(restored.publisherToken);
            publisherControlAddress(restored.controlAddress);
            publicationOrdinal(restored.publicationOrdinal);
            if (restored.workingOrders === undefined) throw new Error("Worker restore 基线缺少同一游标的委托状态");
          } catch (error) {
            // 成功响应或新 ingress 均已表明旧 authority 不再可用；保留可见缓存但关闭真实发送通道。
            if (error !== closingCancellation && (restoreCommitted || ingressGeneration > requestedGeneration)) {
              notifyFailure({ code: "WASM_WORKER_RESTORE_BASELINE", where: "worker-host.load", message: error instanceof Error ? error.message : String(error), cause: error }, true);
            }
            throw error;
          } finally {
            restoringGeneration = null;
          }
          if (disposed || closing || currentGeneration !== requestedGeneration && currentGeneration !== restored.nextGeneration) throw new Error("Worker restore 响应属于已过期 generation");
          const baseline = restored;
          currentGeneration = restored.nextGeneration;
          authorityTerminal = null;
          onRestored?.();
          baselineEpoch += 1;
          cachedBaseline = baseline;
          baselineFailure = restored.failure ?? null;
          if (baselineFailure !== null) observeAuthorityFailure(baselineFailure);
          acceptedPublicationOrdinal = publicationOrdinal(restored.publicationOrdinal);
          baselinePublisherToken = publisherToken(restored.publisherToken);
          baselineControlAddress = publisherControlAddress(restored.controlAddress);
          if (callback !== null && deliveredGeneration !== baseline.generation) {
            deliverLiveBaseline(baseline);
            await armPublisher(restored.nextGeneration);
          }
          requests.cancelGeneration(requestedGeneration, new Error("Worker 请求因 generation 前进已取消；请求属于已过期会话 generation（响应属于已过期 generation）"));
        },
        async queryPublicReports(query: PublicReportQuery): Promise<PublicReportPage> {
          const requestedGeneration = currentGeneration;
          const response = await requests.request({ type: "publicReports", requestId: requests.nextRequestId(), generation: requestedGeneration, query }, "publicReports");
          if (disposed || closing || currentGeneration !== requestedGeneration) throw new Error("Worker 响应属于已过期或已销毁 generation");
          return normalizePublicReportPage(response.page);
        },
        async publicReportById(id: string): Promise<PublicReportSummary> {
          const requestedGeneration = currentGeneration;
          const response = await requests.request({ type: "publicReportById", requestId: requests.nextRequestId(), generation: requestedGeneration, id }, "publicReportById");
          if (disposed || closing || currentGeneration !== requestedGeneration) throw new Error("Worker 响应属于已过期或已销毁 generation");
          return normalizePublicReportById(response.report);
        },
      };
    }
  });
}

export const MAX_SPEED = Infinity;
