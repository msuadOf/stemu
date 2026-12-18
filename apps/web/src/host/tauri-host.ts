import { ObserverLease } from "./observer-resync.ts";
import { parseNewGameFeatureSupport, type NewGameFeatureSupport } from "./new-game-features.ts";
import { isRecoverableAuthorityFailure } from "./protocol-failure.ts";
import { isNewObserverDelivery, observerOrdinal, runObserverResync } from "./observer-resync.ts";
import { checkRightsSubscriptionFailure, createRightsSubscription } from "./rights-subscription.ts";
import { normalizeMarketHistoryRequest, normalizeMarketHistoryPage, wireMarketHistoryRequest } from "./market-history.ts";
import { normalizeCurrentMinuteHistoryRequest, normalizeCurrentMinuteHistoryResponse, wireCurrentMinuteHistoryRequest } from "./current-minute-history.ts";
import { normalizePersonalTradeHistoryRequest, normalizePersonalTradeHistoryPage, wirePersonalTradeHistoryRequest } from "./personal-trade-history.ts";
import { normalizeConfirmationCursor, normalizePersonalTradeConfirmations } from "./intraday-average.ts";
import { normalizeIntradayAverageInput, normalizeIntradayAverageCurveInput, normalizeIntradayAverageCurveResult } from "./intraday-average.ts";
import { isReportCorrectionPrepareRejection, parseHostFailure } from "./protocol-failure.ts";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { HistoricalStockData, PublicReportPage, PublicReportQuery, PublicReportSummary, SaveSlot, SessionSetup, StockCode } from "../types/engine.ts";
import type { PausePreferences } from "../types/generated/PausePreferences.ts";
import type { EngineHost } from "./engine-host.ts";
import { createCompanyReadQueries } from "./company-read.ts";
import { CompanyWriteRejectedError, createCompanyWriteCommands, parseCompanyWriteFailure } from "./company-write.ts";
import { describeWasmFailure } from "./wasm-failure.ts";
import { createProtocolUpdate, type HostFailure, type HostUpdate, UI_TARGET_HZ } from "./host-update.ts";
import { TauriTimelineState, type TauriBaselineResponse } from "./tauri-timeline-state.ts";
import { normalizePublicReportById, normalizePublicReportPage } from "./serde-normalize.ts";
import { assertValidSpeedMultiplier, parseSpeedMetrics } from "./speed.ts";
import { normalizePlayerWorkingOrders, type PlayerWorkingOrder } from "./player-working-orders.ts";
import { parseNpcDecisionDiagnostics, type NpcDecisionTraceRecord } from "./npc-decision-trace.ts";
import type { IndicatorInput, IndicatorResults } from "../components/indicator-results.ts";
import { normalizeIndicatorInput, normalizeIndicatorResults } from "./indicator-transport.ts";
import { parseHistoricalStockData } from "./stock-history.ts";
import { parseInitialAllocation } from "./initial-allocation.ts";
import { parseMarketMonitor } from "./market-monitor.ts";
import { decodeTickBatchEnvelope } from "./protocol/binary.ts";
import { exact } from "./protocol/guards.ts";
import { wireIntentOf } from "./protocol/stock-identity.ts";
import {
  wireAllowedKeys,
  wireCanonicalDecimal,
  wireNonEmptyText,
  wireRecord,
} from "./wire-codec.ts";

type EngineEventPayload = {
  readonly session_id: string;
  readonly timeline_id: string;
  readonly update: unknown;
  readonly publication_ordinal?: string;
  readonly observer_lease?: string;
};

type EngineFailurePayload = {
  readonly session_id: string;
  readonly timeline_id: string;
  readonly code: string;
  readonly where: string;
  readonly message: string;
  readonly events: readonly unknown[];
  readonly publication_ordinal?: string;
  readonly observer_lease?: string;
  readonly cause?: unknown;
  readonly context?: unknown;
  readonly recoverable?: boolean | null;
  readonly recoveryActions?: readonly string[] | null;
};

const record = (value: unknown, where: string) => wireRecord(value, where);
const text = (value: unknown, where: string) => wireNonEmptyText(value, where);
const generation = (value: unknown, where: string) => wireCanonicalDecimal(value, where);

export function parseTauriEventPayload(value: unknown): EngineEventPayload {
  const source = record(value, "Tauri engine-event");
  wireAllowedKeys(source, ["session_id", "timeline_id", "update"], ["publication_ordinal", "observer_lease"], "Tauri engine-event", "Tauri engine-event 字段不符合完整协议更新契约");
  const ordinal = Object.hasOwn(source, "publication_ordinal") ? generation(source.publication_ordinal, "Tauri engine-event.publication_ordinal") : undefined;
  return { session_id: text(source.session_id, "Tauri engine-event.session_id"), timeline_id: text(source.timeline_id, "Tauri engine-event.timeline_id"), update: source.update, ...(ordinal === undefined ? {} : { publication_ordinal: ordinal, observer_lease: generation(source.observer_lease, "Tauri engine-event.observer_lease") }) };
}

export function tauriPausePreferenceArgs(sessionId: string, preferences: PausePreferences): { readonly sessionId: string; readonly preferences: PausePreferences } {
  return { sessionId, preferences };
}

function parseHostCapabilities(value: unknown): { npcDecisionDiagnostics: boolean; newGameFeatures: NewGameFeatureSupport | undefined } {
  const source = record(value, "Tauri host_capabilities");
  const extra = Object.keys(source).filter(key => key !== "npcDecisionDiagnostics" && key !== "newGameFeatures");
  if (extra.length > 0 || typeof source.npcDecisionDiagnostics !== "boolean") throw new Error("Tauri 宿主能力响应不符合契约");
  return { npcDecisionDiagnostics: source.npcDecisionDiagnostics, newGameFeatures: source.newGameFeatures === undefined ? undefined : parseNewGameFeatureSupport(source.newGameFeatures, "Tauri host_capabilities.newGameFeatures") };
}

function parseFailurePayload(value: unknown): EngineFailurePayload {
  const source = record(value, "Tauri engine-failure");
  const required = ["session_id", "timeline_id", "code", "message", "events"];
  const optional = ["where", "cause", "context", "recoverable", "recoveryActions", "publication_ordinal", "observer_lease"];
  if (required.some((key) => !Object.hasOwn(source, key)) || Object.keys(source).some((key) => !required.includes(key) && !optional.includes(key))) {
    throw new Error("Tauri engine-failure 字段不符合契约");
  }
  if (!Array.isArray(source.events) || source.events.length !== 0) throw new Error("Tauri engine-failure 不得携带旧版 flat events");
  const details = Object.fromEntries(Object.entries(source).filter(([key]) => ["code", "where", "message", "cause", "context", "recoverable", "recoveryActions"].includes(key)));
  const failure = parseHostFailure(details, "tauri-host.engine-failure");
  return {
    session_id: text(source.session_id, "Tauri engine-failure.session_id"),
    timeline_id: text(source.timeline_id, "Tauri engine-failure.timeline_id"),
    ...failure,
    ...(Object.hasOwn(source, "observer_lease") ? { observer_lease: generation(source.observer_lease, "Tauri engine-failure.observer_lease") } : {}),
    events: source.events,
    ...(Object.hasOwn(source, "publication_ordinal") ? { publication_ordinal: generation(source.publication_ordinal, "Tauri engine-failure.publication_ordinal") } : {}),
  };
}

function parseRestore(value: unknown): TauriBaselineResponse {
  const source = record(value, "Tauri restore_session");
  const required = ["snapshot", "timeline_id", "generation", "civil_date", "stock_catalog", "company_catalog"];
  const optional = ["working_orders", "intraday", "publication_ordinal", "observer_lease", "latest_checkpoint", "failure"];
  if (required.some(key => !Object.hasOwn(source, key)) || Object.keys(source).some(key => !required.includes(key) && !optional.includes(key))) {
    throw new Error("Tauri restore_session 响应字段无效");
  }
  const hasOrders = Object.hasOwn(source, "working_orders");
  const hasOrdinal = Object.hasOwn(source, "publication_ordinal");
  if (hasOrders !== hasOrdinal) throw new Error("Tauri 基线必须同时携带委托与发布游标");
  const checkpoint = Object.hasOwn(source, "latest_checkpoint") ? { latest_checkpoint: source.latest_checkpoint } : {};
  const intraday = Object.hasOwn(source, "intraday") ? { intraday: source.intraday } : {};
  const fence = hasOrdinal ? { observer_lease: generation(source.observer_lease, "Tauri baseline observer_lease"), working_orders: source.working_orders, publication_ordinal: generation(source.publication_ordinal, "Tauri baseline publication_ordinal") } : {};
  return { snapshot: source.snapshot, stock_catalog: source.stock_catalog, company_catalog: source.company_catalog, civil_date: source.civil_date, timeline_id: text(source.timeline_id, "Tauri restore_session.timeline_id"), generation: generation(source.generation, "Tauri restore_session.generation"), ...fence, ...checkpoint, ...intraday, ...(source.failure === undefined ? {} : { failure: parseHostFailure(source.failure) }) };
}

/** 验证桥读取实际owner身份并操作真实监听生命周期，不能替换invoke或接纳策略。 */
export interface TauriContractIdentity {
  subscribePaused(onUpdate: Parameters<EngineHost["start"]>[0], onFailure?: Parameters<EngineHost["start"]>[1]): Promise<void>;
  readonly sessionId: string;
  generation(): string;
  observerLease(): string;
  staleDeliveries(): number;
  holdObserver(): Promise<void>;
  acknowledgementsSettled(): Promise<void>;
  disconnectObserver(): void;
  reconnectObserver(): Promise<void>;
}
const contractOwners = import.meta.env?.MODE === "e2e" && import.meta.env.VITE_SESSION_AUTHORITY_CONTRACT === "1"
  ? new WeakMap<EngineHost, TauriContractIdentity>() : null;
export function tauriIdentityForContract(host: EngineHost): TauriContractIdentity {
  const identity = contractOwners?.get(host);
  if (identity === undefined) throw new Error("实际Tauri owner没有启用e2e独立构建合同身份读取");
  return identity;
}

export async function createTauriHost(setup: SessionSetup, seed: bigint): Promise<EngineHost> {
  let sessionId: string | null = null;
  const timeline = new TauriTimelineState();
  let callback: ((update: HostUpdate) => void | boolean) | null = null;
  let fatalCallback: ((failure: HostFailure) => void) | null = null;
  let baselineUnavailable = false;
  let observationGap = false;
  let heldCorrectionFailure: EngineFailurePayload | null = null;
  let observerResync: { readonly generation: string; readonly task: Promise<void> } | null = null;
  let publicationFloor: bigint | null = null;
  let transportLease = 1n;
  let leaseUncertain = false;
  let ackChain: Promise<void> = Promise.resolve();
  let running = false;
  let staleContractDeliveries = 0;
  let disposed = false;
  let eventUnlisten: UnlistenFn | null = null;
  let failureUnlisten: UnlistenFn | null = null;
  let eventChannel: Channel<unknown> | null = null;
  let channelActive = false;
  let npcDiagnosticsEnabled = false;
  let newGameFeatures: NewGameFeatureSupport | undefined;
  let deliveredGeneration: string | null = null;
  let companyWriteFailure: HostFailure | null = null;
  let baselineFailure: HostFailure | null = null;
  let companyWriteEpoch = 0;

  const fail = (failure: HostFailure) => {
    if (companyWriteFailure !== null && companyWriteFailure.recoverable !== true) return;
    companyWriteEpoch += 1;
    if (!isRecoverableAuthorityFailure(failure, timeline.currentGeneration())) companyWriteFailure ??= failure;
    running = false;
    if (failure.code === "CATALOG_BASELINE_FAILED") baselineUnavailable = true;
    fatalCallback?.(companyWriteFailure ?? failure);
  };

  function deliverOrderedFailure(payload: EngineFailurePayload): void {
    if (payload.observer_lease !== undefined && payload.observer_lease !== transportLease.toString()) return;
    if (payload.publication_ordinal !== undefined && payload.observer_lease === undefined) throw new Error("有序故障缺少 observer lease");
    const ordinal = payload.publication_ordinal;
    const covered = ordinal !== undefined && !isNewObserverDelivery(ordinal, publicationFloor?.toString() ?? null);
    const correction = isReportCorrectionPrepareRejection(payload, "desktop", timeline.currentGeneration());
    // Only transient, ordered corrections can be superseded by a baseline.
    // Latched authority failures and durable-save failures remain meaningful.
    if (correction && covered) return;
    if (correction && ordinal !== undefined && observationGap) {
      if (isNewObserverDelivery(ordinal, heldCorrectionFailure?.publication_ordinal ?? null)) heldCorrectionFailure = payload;
      return;
    }
    fail(payload);
    if (ordinal !== undefined && !covered && !observationGap) {
      publicationFloor = BigInt(ordinal);
      acknowledgeObserver(payload.session_id, payload.timeline_id, ordinal, payload.observer_lease!);
    }
  }

  function acknowledgeObserver(sid: string, tid: string, ordinal: string, lease: string): void {
    const currentGeneration = timeline.captureGeneration();
    ackChain = ackChain.then(async () => {
      if (disposed || !timeline.matchesTimeline(tid) || observationGap || lease !== transportLease.toString()) return;
      await invoke("engine_ack_observer", { sessionId: sid, generation: currentGeneration, observerLease: lease, ordinal });
    }).catch((error: unknown) => {
      if (disposed || !timeline.matchesTimeline(tid) || observationGap || (String(error).includes("STALE_SESSION_GENERATION") || String(error).includes("STALE_OBSERVER_LEASE"))) return;
      // 即使市场已停止且发送者永远不会产生缺口，也可重置观察窗口。
      observationGap = true;
      void requestObserverResync().catch((resumeError: unknown) => {
        if (disposed || !timeline.matchesTimeline(tid)) return;
        fatalCallback?.({
          code: "OBSERVER_ACK_FAILED",
          where: "tauri-host.engine_ack_observer",
          message: `确认失败：${String(error)}；重同步失败：${String(resumeError)}`,
          recoverable: true,
          recoveryActions: ["重新建立观察会话"],
        });
      });
    });
  }

  const historyQuery = async (kind: string, data: unknown): Promise<unknown> => {
    const cursor = timeline.captureQueryCursor();
    const response = record(await invoke<unknown>("host_history_query", { sessionId: requireSession(), generation: cursor.generation, query: { kind, data } }), "Tauri 历史查询响应");
    exact(response, ["generation", "value"], "Tauri 历史查询响应");
    assertResponseCurrent(cursor.generation, "historyQuery");
    timeline.assertQueryCursor(cursor, generation(response.generation, "Tauri 历史查询 generation"), "Tauri 历史查询响应属于已过期会话 generation");
    return response.value;
  };

  const invokeBaseline = async (command: string, args: Record<string, unknown>): Promise<unknown> => {
    try { return await invoke<unknown>(command, args); }
    catch (error) {
      if (command === "restore_session" && error !== null && typeof error === "object" && Object.hasOwn(error, "replacement")) {
        // 已声明提交，损坏的回执也不能继续使用旧代入口。
        baselineUnavailable = true;
        running = false;
        const envelope = record(error, "Tauri 已提交恢复失败");
        exact(envelope, ["failure", "replacement", "timeline_id"], "Tauri 已提交恢复失败");
        const receipt = record(envelope.replacement, "Tauri commit 回执");
        exact(receipt, ["previous_generation", "generation"], "Tauri commit 回执");
        const previous = generation(receipt.previous_generation, "commit.previous_generation");
        const next = generation(receipt.generation, "commit.generation");
        timeline.acceptCommittedReplacement(previous, next, text(envelope.timeline_id, "commit.timeline_id"));
        baselineUnavailable = true;
        running = false;
        const failure = parseHostFailure(envelope.failure);
        fail(failure);
        throw new Error(failure.message, { cause: failure });
      }
      if (error !== null && typeof error === "object" && (error as Record<string, unknown>).code === "CATALOG_BASELINE_FAILED") {
        // 已声明目录不变量失败，错误载体损坏也不能恢复旧 authority 的提交权限。
        baselineUnavailable = true;
        running = false;
        let failure: HostFailure;
        try { failure = parseHostFailure(error); }
        catch (protocolError) {
          fail({ code: "TAURI_BASELINE_PROTOCOL", where: "tauri-host.invokeBaseline", message: protocolError instanceof Error ? protocolError.message : String(protocolError), cause: protocolError });
          throw protocolError;
        }
        fail(failure);
        throw new Error(failure.message, { cause: failure });
      }
      throw error;
    }
  };

  function handleEngineEvent(rawPayload: unknown): void {
    try {
      const envelope = record(rawPayload, "Tauri engine-event");
      if (Object.hasOwn(envelope, "gap")) {
        exact(envelope, ["session_id", "timeline_id", "gap", "observer_lease"], "Tauri 观察流缺口");
        if (generation(envelope.observer_lease, "Tauri gap observer_lease") !== transportLease.toString()) return;
        const sid = text(envelope.session_id, "Tauri 观察流 session_id");
        const tid = text(envelope.timeline_id, "Tauri 观察流 timeline_id");
        if (sid !== sessionId || !timeline.matchesTimeline(tid) || disposed || observationGap) return;
        const gap = record(envelope.gap, "Tauri 观察流缺口");
        exact(gap, ["through"], "Tauri 观察流缺口");
        const through = generation(gap.through, "Tauri 观察流缺口序号");
        observationGap = true;
        void requestObserverResync().catch((error: unknown) => {
          if (disposed || !timeline.matchesTimeline(tid)) return;
          fatalCallback?.({
            code: "OBSERVER_RESYNC_REQUIRED",
            where: "tauri-host.engine-event",
            message: `观察流至少到 ${through} 存在缺口，恢复失败：${error instanceof Error ? error.message : String(error)}。权威市场未因此暂停。`,
            recoverable: true,
            recoveryActions: ["重新建立观察会话"],
          });
        });
        return;
      }
      const payload = parseTauriEventPayload(rawPayload);
      if (payload.session_id !== sessionId || !timeline.matchesTimeline(payload.timeline_id) || disposed || observationGap) return;
      if (payload.observer_lease !== undefined && payload.observer_lease !== transportLease.toString()) {
        if (contractOwners !== null) staleContractDeliveries += 1;
        return;
      }
      const ordinal = payload.publication_ordinal === undefined ? null : BigInt(payload.publication_ordinal);
      if (payload.publication_ordinal !== undefined && !isNewObserverDelivery(payload.publication_ordinal, publicationFloor?.toString() ?? null)) {
        acknowledgeObserver(payload.session_id, payload.timeline_id, payload.publication_ordinal, payload.observer_lease!);
        return;
      }
      if (callback === null) return;
      let accepted = false;
      try { accepted = callback(createProtocolUpdate(timeline.currentGeneration(), payload.update)) !== false; }
      catch { /* Renderer exceptions are observer failures, not engine failures. */ }
      if (!accepted) {
        observationGap = true;
        callback = null;
        deliveredGeneration = null;
        fatalCallback?.({
          code: "OBSERVER_DELIVERY_REJECTED",
          where: "tauri-host.engine-event",
          message: "观察者拒绝增量；权威市场未暂停。",
          recoverable: true,
          recoveryActions: ["重新建立观察会话"],
        });
        return;
      }
      if (payload.publication_ordinal !== undefined && ordinal !== null) {
        publicationFloor = ordinal;
        acknowledgeObserver(payload.session_id, payload.timeline_id, payload.publication_ordinal, payload.observer_lease!);
      }
    } catch (error) {
      fail({ code: "TAURI_EVENT_PROTOCOL", where: "tauri-host.engine-event", cause: error, message: error instanceof Error ? error.message : String(error) });
    }
  }

  async function bindObserverListeners(): Promise<void> {
    eventUnlisten = await listen<unknown>("engine-event", (event) => {
      handleEngineEvent(event.payload);
    });
    failureUnlisten = await listen<unknown>("engine-failure", (event) => {
      try {
        const payload = parseFailurePayload(event.payload);
        if (payload.session_id !== sessionId || !timeline.matchesTimeline(payload.timeline_id) || disposed) return;
        deliverOrderedFailure(payload);
      } catch (error) {
        fail({ code: "TAURI_FAILURE_PROTOCOL", where: "tauri-host.engine-failure", cause: error, message: error instanceof Error ? error.message : String(error) });
      }
    });
    channelActive = true;
  }

  try {
    await bindObserverListeners();
    eventChannel = new Channel<unknown>((rawMessage) => {
      if (!channelActive) return;
      try {
        if (rawMessage instanceof ArrayBuffer || rawMessage instanceof Uint8Array) {
          handleEngineEvent(decodeTickBatchEnvelope(rawMessage, "Tauri Channel engine-event"));
        } else {
          handleEngineEvent(rawMessage);
        }
      } catch (error) {
        fail({ code: "TAURI_EVENT_PROTOCOL", where: "tauri-host.engine-event", cause: error, message: error instanceof Error ? error.message : String(error) });
      }
    });
    sessionId = text(await invoke<unknown>("create_session", { setup, seed: seed.toString(), onEvent: eventChannel }), "Tauri create_session.session_id");
    timeline.setInitialTimeline(sessionId);
    const initialBaseline = parseRestore(await invokeBaseline("engine_baseline", { sessionId, generation: timeline.currentGeneration() }));
    timeline.installInitialBaseline(initialBaseline);
    if (initialBaseline.observer_lease !== undefined) transportLease = BigInt(initialBaseline.observer_lease);
    baselineFailure = initialBaseline.failure ?? null;
    publicationFloor = initialBaseline.publication_ordinal === undefined ? null : BigInt(initialBaseline.publication_ordinal);
    const hostCapabilities = parseHostCapabilities(await invoke<unknown>("host_capabilities"));
    npcDiagnosticsEnabled = hostCapabilities.npcDecisionDiagnostics;
    newGameFeatures = hostCapabilities.newGameFeatures;
  } catch (error) {
    disposed = true;
    channelActive = false;
    if (eventChannel !== null) {
      eventChannel.onmessage = () => {};
      eventChannel = null;
    }
    const ownedSessionId = sessionId;
    sessionId = null;
    timeline.clearForDispose();
    const cleanup: { name: string; release: () => void | Promise<unknown> }[] = [];
    if (eventUnlisten !== null) cleanup.push({ name: "engine-event listener", release: eventUnlisten });
    if (failureUnlisten !== null) cleanup.push({ name: "engine-failure listener", release: failureUnlisten });
    if (ownedSessionId !== null) cleanup.push({ name: "stop_session", release: () => invoke("stop_session", { sessionId: ownedSessionId }) });
    const results = await Promise.allSettled(cleanup.map(({ release }) => Promise.resolve().then(release)));
    const cleanupErrors = results.flatMap((result, index) => result.status === "rejected"
      ? [new Error(`${cleanup[index]!.name} 清理失败：${result.reason instanceof Error ? result.reason.message : String(result.reason)}`, { cause: result.reason })]
      : []);
    const message = `Tauri 会话初始化失败：${error instanceof Error ? error.message : String(error)}`;
    if (cleanupErrors.length > 0) throw new AggregateError([error, ...cleanupErrors], `${message}；${cleanupErrors.map((failure) => failure.message).join("；")}`, { cause: error });
    throw new Error(message, { cause: error });
  }

  const assertBaselineAvailable = (): void => {
    if (baselineUnavailable) throw new Error("Tauri 权威 baseline 已失效，须重新同步或重开会话");
  };

  const requireSession = (): string => {
    if (disposed) throw new Error("Tauri 会话已销毁，操作已取消");
    assertBaselineAvailable();
    if (sessionId === null) throw new Error("Tauri 会话尚未就绪");
    return sessionId;
  };

  const assertResponseCurrent = (generation: string, operation: string): void => {
    if (disposed) throw new Error(`Tauri ${operation} 响应属于已销毁会话`);
    assertBaselineAvailable();
    timeline.assertGeneration(generation, `Tauri ${operation} 响应属于已过期 generation`);
  };

  const deliverInstalledBaseline = async (baseline: HostUpdate, operation: string): Promise<void> => {
    deliveredGeneration = null;
    if (callback === null) return;
    try {
      if (callback(baseline) === false) throw new Error(`Tauri 消费者拒绝 ${operation} baseline，未确认观察者接纳`);
    } catch (error) {
      callback = null;
      throw error;
    }
    deliveredGeneration = baseline.generation;
  };

  const observerLease = new ObserverLease();
  async function holdObserverForResync(capturedGeneration: string): Promise<void> {
    const sid = requireSession();
    if (leaseUncertain) {
      const proof = parseRestore(await invokeBaseline("engine_baseline", { sessionId: sid, generation: capturedGeneration }));
      if (proof.observer_lease === undefined) throw new Error("观察者 lease 状态未知，不能继续放行");
      transportLease = BigInt(proof.observer_lease);
    }
    const nextLease = transportLease + 1n;
    try {
      await invoke("engine_hold_observer", { sessionId: sid, generation: capturedGeneration, observerLease: nextLease.toString(), held: true });
      transportLease = nextLease;
      leaseUncertain = false;
    } catch (error) { leaseUncertain = true; throw error; }
    assertResponseCurrent(capturedGeneration, "observerResync.hold");
    observationGap = true;
  }
  function requestObserverResync(): Promise<void> {
    const capturedGeneration = timeline.captureGeneration();
    if (observerResync?.generation === capturedGeneration) return observerResync.task;
    const task = (async () => {
      const sid = requireSession();
      await runObserverResync({
        lease: observerLease.replace(capturedGeneration),
        assertCurrent: () => assertResponseCurrent(capturedGeneration, "observerResync"),
        async hold() {
          await holdObserverForResync(capturedGeneration);
        },
        floor: () => publicationFloor?.toString() ?? null,
        async capture() {
          const value = parseRestore(await invokeBaseline("engine_baseline", { sessionId: sid, generation: capturedGeneration }));
          if (value.observer_lease !== transportLease.toString()) throw new Error("观察基线不属于当前 observer lease");
          return { ordinal: observerOrdinal(value.publication_ordinal), value };
        },
        async fence({ ordinal }) {
          try {
            await invoke("engine_resume_observer", { sessionId: sid, generation: capturedGeneration, observerLease: transportLease.toString(), ordinal });
            return true;
          } catch (error) {
            if (String(error).includes("OBSERVER_BASELINE_STALE")) return false;
            throw error;
          }
        },
        async install({ ordinal, value }) {
          if (callback === null) throw new Error("观察流已没有基线消费者");
          const baseline = timeline.replaceRefreshedBaseline(value, capturedGeneration);
          await deliverInstalledBaseline(baseline, "observerResync");
          assertResponseCurrent(capturedGeneration, "observerResync.install");
          publicationFloor = BigInt(ordinal);
          baselineFailure = value.failure ?? null;
          if (baselineFailure !== null) fail(baselineFailure);
        },
        async release() {
          observationGap = false;
          try {
            await invoke("engine_hold_observer", { sessionId: sid, generation: capturedGeneration, observerLease: transportLease.toString(), held: false });
            assertResponseCurrent(capturedGeneration, "observerResync.release");
            if (!observationGap && heldCorrectionFailure !== null) {
              const pending = heldCorrectionFailure;
              heldCorrectionFailure = null;
              if (timeline.matchesTimeline(pending.timeline_id)) deliverOrderedFailure(pending);
            }
            return !observationGap;
          } catch (error) {
            if (!disposed && timeline.currentGeneration() === capturedGeneration) observationGap = true;
            throw error;
          }
        },
      });
    })();
    const settled = task.finally(() => {
      if (observerResync?.task === settled) observerResync = null;
    });
    observerResync = { generation: capturedGeneration, task: settled };
    return settled;
  }

  // 验证订阅和产品start使用同一接纳路径；订阅本身不推进市场。
  async function attachConsumer(onUpdate: Parameters<EngineHost["start"]>[0], onFatalError?: Parameters<EngineHost["start"]>[1]): Promise<boolean> {
    callback = onUpdate;
    fatalCallback = onFatalError ?? null;
    if (observationGap || observerResync?.generation === timeline.currentGeneration()) {
      await requestObserverResync();
      if (running) return true;
    }
    const baseline = timeline.baselineForDelivery();
    if (baseline !== null && deliveredGeneration !== baseline.generation) {
      if (callback(baseline) === false) {
        callback = null;
        throw new Error("Tauri 消费者拒绝 cached baseline，未确认观察者接纳");
      }
      deliveredGeneration = baseline.generation;
    }
    if (baselineFailure !== null) {
      fail(baselineFailure);
      if (!baselineFailure.recoverable) throw new Error(baselineFailure.message, { cause: baselineFailure });
    }
    return false;
  }
  const host: EngineHost = {
    subscribeRightsOffering: createRightsSubscription(async (eventId, requestedShares) => {
      if (companyWriteFailure !== null) throw new Error("Tauri 配股认购的当前 authority 已失效", { cause: companyWriteFailure });
      const sessionId = requireSession();
      const cursor = timeline.captureQueryCursor();
      const epoch = companyWriteEpoch;
      const assertCurrent = (responseGeneration = cursor.generation) => {
        if (companyWriteFailure !== null || epoch !== companyWriteEpoch) throw new Error("Tauri 配股认购确认已过期；结果未知，请核对权威状态");
        assertResponseCurrent(cursor.generation, "rights_subscription");
        timeline.assertQueryCursor(cursor, responseGeneration, "Tauri 配股认购确认已过期；结果未知，请核对权威状态");
      };
      try {
        const response = record(await invoke<unknown>("subscribe_rights_offering", { sessionId, generation: cursor.generation, eventId, requestedShares }), "Tauri 配股认购");
        exact(response, ["generation", "receipt"], "Tauri 配股认购");
        assertCurrent(generation(response.generation, "Tauri 配股认购.generation"));
        return response.receipt;
      } catch (error) {
        try { assertCurrent(); } catch (stale) { throw new Error("Tauri 配股认购确认已过期；结果未知，请核对权威状态", { cause: new AggregateError([stale], "认购确认已过期", { cause: error }) }); }
        if (error !== null && typeof error === "object" && Object.hasOwn(error, "kind") && ["RightsSubscription", "PlayerProposal", "ReportCorrection"].includes(String((error as Record<string, unknown>).kind))) {
          let rejection: CompanyWriteRejectedError;
          try { rejection = new CompanyWriteRejectedError(parseCompanyWriteFailure(error)); }
          catch (decoderError) { throw new AggregateError([decoderError], "Tauri 配股认购 typed 拒绝不符合协议", { cause: error }); }
          checkRightsSubscriptionFailure(rejection, eventId, "0");
          throw rejection;
        }
        throw error instanceof Error ? error : new Error(`Tauri 配股认购失败：${describeWasmFailure(error)}`, { cause: error });
      }
    }),
    ...createCompanyWriteCommands(async command => {
      if (companyWriteFailure !== null) throw new Error("Tauri 公司写命令的当前 authority 已失效，须正常恢复新会话后再核对", { cause: companyWriteFailure });
      const id = requireSession();
      const cursor = timeline.captureQueryCursor();
      const writeEpoch = companyWriteEpoch;
      const assertCurrent = (responseGeneration = cursor.generation) => {
        if (companyWriteFailure !== null) throw new Error("Tauri 公司写命令确认属于已失效 authority；结果未知，请核对权威状态", { cause: companyWriteFailure });
        if (writeEpoch !== companyWriteEpoch) throw new Error("Tauri 公司写命令确认属于更正拒绝前的旧提交，已过期；结果未知，请核对权威状态");
        assertResponseCurrent(cursor.generation, "company_write");
        timeline.assertQueryCursor(cursor, responseGeneration, "Tauri 公司写命令确认属于已过期 baseline/generation；结果未知，请核对权威状态");
      };
      const [name, payload] = command.kind === "ProposePlayerCompanyAction"
        ? ["propose_player_company_action", { proposal: command.proposal }] as const
        : command.kind === "EnqueueReportCorrection"
          ? ["enqueue_report_correction", { request: command.request }] as const
          : ["cancel_report_correction", { operationId: command.operation_id }] as const;
      let raw: unknown;
      try { raw = await invoke<unknown>(name, { sessionId: id, generation: cursor.generation, ...payload }); }
      catch (original) {
        let rejection: Error;
        const failureKind = original !== null && typeof original === "object" && Object.hasOwn(original, "kind") ? (original as Record<string, unknown>).kind : undefined;
        if (failureKind === "PlayerProposal" || failureKind === "ReportCorrection") {
          try { rejection = new CompanyWriteRejectedError(parseCompanyWriteFailure(original)); }
          catch (decoderError) { rejection = new AggregateError([decoderError], "Tauri 公司写命令 typed 拒绝不符合协议", { cause: original }); }
        } else rejection = original instanceof Error ? original : new Error(`Tauri 公司写命令失败：${describeWasmFailure(original)}`, { cause: original });
        try { assertCurrent(); }
        catch (stale) { throw new Error(stale instanceof Error ? stale.message : "Tauri 公司写命令确认已过期", { cause: rejection }); }
        throw rejection;
      }
      assertCurrent();
      const response = record(raw, `Tauri ${name}`);
      exact(response, command.kind === "ProposePlayerCompanyAction" ? ["generation", "receipt"] : ["generation", "operation_id"], `Tauri ${name}`);
      assertCurrent(generation(response.generation, `Tauri ${name}.generation`));
      return command.kind === "ProposePlayerCompanyAction" ? { receipt: response.receipt } : { operation_id: response.operation_id };
    }, () => timeline.baselineForRead().catalogResolver, "0"),
    ...createCompanyReadQueries(async query => {
      assertBaselineAvailable();
      const cursor = timeline.captureQueryCursor();
      let raw: unknown;
      try { raw = await invoke<unknown>("company_read_query", { sessionId: requireSession(), generation: cursor.generation, query }); }
      catch (error) { throw new Error(`Tauri 公司查询被拒绝：${describeWasmFailure(error)}`, { cause: error }); }
      const response = record(raw, "Tauri company_read_query");
      exact(response, ["generation", "owner", "value"], "Tauri company_read_query");
      assertResponseCurrent(cursor.generation, "company_read_query");
      timeline.assertQueryCursor(cursor, generation(response.generation, "Tauri company_read_query.generation"), "Tauri 公司查询响应属于已过期会话 generation");
      return { owner: response.owner, value: response.value };
    }, () => timeline.baselineForRead().catalogResolver, "0"),
    capabilities: { deliveryModes: [], targetUiHz: UI_TARGET_HZ, sharedMemory: false, reconnect: false, publicCompanyReports: true, personalTradeHistory: true, indicatorCapabilities: { intradayAverage: true, macd: true, priceKdj: true, candleKdj: true }, npcDecisionDiagnostics: npcDiagnosticsEnabled, get newGameFeatures() { return newGameFeatures; } },
    async start(onUpdate, onFatalError) {
      if (disposed) throw new Error("Tauri 会话已经销毁，不能重新启动");
      const id = requireSession();
      if (await attachConsumer(onUpdate, onFatalError)) return;
      const generation = timeline.captureGeneration();
      await invoke("resume_session", { sessionId: id });
      assertResponseCurrent(generation, "start");
      running = true;
    },
    async stop() {
      const id = requireSession();
      const generation = timeline.captureGeneration();
      await invoke("pause_session", { sessionId: id });
      assertResponseCurrent(generation, "stop");
      running = false;
    },
    async dispose() {
      if (disposed) return;
      disposed = true;
      channelActive = false;
      if (eventChannel !== null) {
        eventChannel.onmessage = () => {};
        eventChannel = null;
      }
      const id = sessionId;
      sessionId = null;
      callback = null;
      timeline.clearForDispose();
      eventUnlisten?.();
      failureUnlisten?.();
      try {
        if (id !== null) await invoke("stop_session", { sessionId: id });
      } catch (error) {
        fail({ code: "TAURI_DISPOSE", where: "tauri-host.dispose", cause: error, message: error instanceof Error ? error.message : String(error), context: { sessionId: id } });
        throw error;
      } finally {
        fatalCallback = null;
      }
    },
    async setSpeed(multiplier) {
      assertValidSpeedMultiplier(multiplier);
      const speed = multiplier === Infinity ? "Fastest" : { Fixed: multiplier };
      const generation = timeline.captureGeneration();
      await invoke("set_speed", { sessionId: requireSession(), speed });
      assertResponseCurrent(generation, "setSpeed");
    },
    async setPausePreferences(preferences: PausePreferences) {
      const generation = timeline.captureGeneration();
      await invoke("set_pause_preferences", tauriPausePreferenceArgs(requireSession(), preferences));
      assertResponseCurrent(generation, "setPausePreferences");
    },
    async readSpeedMetrics() {
      const response = await invoke<unknown>("speed_metrics", { sessionId: requireSession() });
      assertBaselineAvailable();
      return parseSpeedMetrics(response);
    },
    async submitIntent(intent) {
      const baseline = timeline.baselineForRead();
      const generation = baseline.generation;
      const wiredIntent = wireIntentOf(intent, baseline.catalogResolver);
      await invoke("enqueue", { sessionId: requireSession(), generation, intent: wiredIntent });
      assertResponseCurrent(generation, "submitIntent");
    },
    snapshot() {
      return timeline.baselineForRead().snapshot;
    },
    tick() {
      return timeline.baselineForRead().snapshot.tick;
    },
    day() {
      return timeline.baselineForRead().snapshot.day;
    },
    async civilDate() {
      const response = record(await invoke<unknown>("civil_date", { sessionId: requireSession(), generation: timeline.currentGeneration() }), "Tauri civil_date");
      assertBaselineAvailable();
      return text(response.value, "Tauri civil_date.value");
    },
    async readQuickArchive() {
      const generation = timeline.captureGeneration();
      const result = await invoke<unknown>("load_desktop_archive", { sessionId: requireSession() });
      assertResponseCurrent(generation, "readQuickArchive");
      return result;
    },
    async save(candidate?: { readonly seq: number; readonly settledDate: string }) {
      const queryGeneration = timeline.captureGeneration();
      const result = await invoke<SaveSlot>("save_session", candidate === undefined
        ? { sessionId: requireSession(), generation: queryGeneration }
        : { sessionId: requireSession(), generation: queryGeneration, candidate });
      if (disposed) throw new Error("Tauri 存档响应属于已过期会话 generation");
      assertBaselineAvailable();
      timeline.assertGeneration(queryGeneration, "Tauri 存档响应属于已过期会话 generation");
      return result;
    },
    async playerWorkingOrders(): Promise<readonly PlayerWorkingOrder[]> {
      timeline.baselineForRead("Tauri 基线尚未就绪，不能查询玩家活动委托");
      const cursor = timeline.captureQueryCursor();
      const queryGeneration = cursor.generation;
      const response = record(await invoke<unknown>("player_working_orders", { sessionId: requireSession(), generation: queryGeneration }), "Tauri player_working_orders");
      assertResponseCurrent(cursor.generation, "query");
      timeline.assertQueryCursor(cursor, generation(response.generation, "Tauri player_working_orders.generation"), "Tauri 玩家活动委托响应属于已过期会话 generation");
      return normalizePlayerWorkingOrders(response.value, timeline.baselineForRead().catalogResolver);
    },
    async queryStockHistory(code: StockCode): Promise<HistoricalStockData> {
      timeline.baselineForRead("Tauri 基线尚未就绪，不能查询股票历史");
      const cursor = timeline.captureQueryCursor();
      // Tauri 命令参数 code 为数值 StockId（ADR 0041）。
      const response = record(await invoke<unknown>("query_stock_history", { sessionId: requireSession(), generation: cursor.generation, code: timeline.baselineForRead().catalogResolver.stockId(code) }), "Tauri query_stock_history");
      assertResponseCurrent(cursor.generation, "query");
      timeline.assertQueryCursor(cursor, generation(response.generation, "Tauri query_stock_history.generation"), "Tauri 股票历史响应属于已过期会话 generation");
      return parseHistoricalStockData(response.value, code, timeline.baselineForRead().catalogResolver);
    },
    async initialAllocation() {
      timeline.baselineForRead("Tauri 基线尚未就绪，不能查询初始分配");
      const cursor = timeline.captureQueryCursor();
      const response = record(await invoke<unknown>("initial_allocation", { sessionId: requireSession(), generation: cursor.generation }), "Tauri 初始分配响应");
      exact(response, ["generation", "value"], "Tauri 初始分配响应");
      if (disposed) throw new Error("Tauri 初始分配响应属于已销毁会话");
      assertResponseCurrent(cursor.generation, "query");
      timeline.assertQueryCursor(cursor, generation(response.generation, "Tauri 初始分配响应.generation"), "Tauri 初始分配响应属于已过期会话 generation");
      return parseInitialAllocation(response.value, timeline.baselineForRead().stockCatalog.map(stock => stock.code), timeline.baselineForRead().catalogResolver);
    },
    async marketMonitor() {
      timeline.baselineForRead("Tauri 基线尚未就绪，不能查询市场监控");
      const cursor = timeline.captureQueryCursor();
      const response = record(await invoke<unknown>("market_monitor", { sessionId: requireSession(), generation: cursor.generation }), "Tauri 市场监控响应");
      exact(response, ["generation", "value"], "Tauri 市场监控响应");
      if (disposed) throw new Error("Tauri 市场监控响应属于已销毁会话");
      assertResponseCurrent(cursor.generation, "query");
      timeline.assertQueryCursor(cursor, generation(response.generation, "Tauri 市场监控响应.generation"), "Tauri 市场监控响应属于已过期会话 generation");
      return parseMarketMonitor(response.value, timeline.baselineForRead().catalogResolver);
    },
    async refreshBaseline() {
      if (publicationFloor !== null || observerResync?.generation === timeline.currentGeneration() || observationGap) return requestObserverResync();
      const queryGeneration = timeline.captureGeneration();
      const restored = parseRestore(await invokeBaseline("engine_baseline", { sessionId: requireSession(), generation: queryGeneration }));
      assertResponseCurrent(queryGeneration, "refreshBaseline");
      if (publicationFloor !== null || restored.publication_ordinal !== undefined || observerResync?.generation === queryGeneration || observationGap) return requestObserverResync();
      // Legacy IPC mocks/hosts without an observation cursor only support a baseline read.
      const baseline = timeline.replaceRefreshedBaseline(restored, queryGeneration);
      await deliverInstalledBaseline(baseline, "refresh");
    },
    async load(slot, onRestored) {
      const id = requireSession();
      const requestedGeneration = timeline.captureGeneration();
      // Rust prepare 不改变旧 owner；commit 使用 RestoreSettings 原样安装运行意图。
      // 提前暂停会让 prepare 拒绝也停掉旧局，因此观察者不另发暂停/恢复命令。
      const response = await invokeBaseline("restore_session", { sessionId: id, generation: requestedGeneration, slot });
      let restored: TauriBaselineResponse;
      let baseline: Extract<HostUpdate, { type: "baseline" }>;
      try {
        // invoke 成功后 engine 已可能提交；完整头部、目录与快照都在同一失效边界。
        restored = parseRestore(response);
        assertResponseCurrent(requestedGeneration, "load");
        baseline = timeline.replaceRestoredBaseline(restored);
        companyWriteFailure = null;
        baselineFailure = restored.failure ?? null;
        if (baselineFailure !== null) running = false;
        observerResync = null;
        heldCorrectionFailure = null;
        ackChain = Promise.resolve();
        observationGap = false;
        transportLease = BigInt(restored.observer_lease ?? "1");
        leaseUncertain = false;
        publicationFloor = restored.publication_ordinal === undefined ? null : BigInt(restored.publication_ordinal);
      } catch (error) {
        baselineUnavailable = true;
        fail({ code: "TAURI_RESTORE_BASELINE", where: "tauri-host.load", message: error instanceof Error ? error.message : String(error), cause: error });
        throw error;
      }
      onRestored?.();
      await deliverInstalledBaseline(baseline, "restore");
      if (baselineFailure !== null) fail(baselineFailure);
    },
    async queryPublicReports(query: PublicReportQuery): Promise<PublicReportPage> {
      const response = record(await invoke<unknown>("public_reports", { sessionId: requireSession(), generation: timeline.currentGeneration(), query }), "Tauri public_reports");
      assertBaselineAvailable();
      return normalizePublicReportPage(response.value);
    },
    async publicReportById(id: string): Promise<PublicReportSummary> {
      const response = record(await invoke<unknown>("public_report_by_id", { sessionId: requireSession(), generation: timeline.currentGeneration(), id }), "Tauri public_report_by_id");
      assertBaselineAvailable();
      return normalizePublicReportById(response.value);
    },
    async npcDecisionTrace(account: number): Promise<readonly NpcDecisionTraceRecord[]> {
      if (!npcDiagnosticsEnabled) throw new Error("Tauri 后端未协商启用 NPC 决策诊断");
      if (!Number.isSafeInteger(account) || account < 0) throw new Error("NPC 账户 ID 必须是非负安全整数");
      const cursor = timeline.captureQueryCursor();
      const queryGeneration = cursor.generation;
      const response = record(await invoke<unknown>("npc_decision_diagnostics", { sessionId: requireSession(), generation: queryGeneration, account }), "Tauri npc_decision_diagnostics");
      assertResponseCurrent(cursor.generation, "query");
      timeline.assertQueryCursor(cursor, generation(response.generation, "Tauri NPC diagnostics generation"), "Tauri NPC 诊断响应属于已过期会话 generation");
      const diagnostics = parseNpcDecisionDiagnostics(response.value, timeline.baselineForRead().catalogResolver);
      if (diagnostics.kind === "unsupported") throw new Error("Tauri 后端未提供 NPC 决策诊断数据");
      return diagnostics.records;
    },
    async calculateIndicators(input: IndicatorInput): Promise<IndicatorResults> {
      const normalized = normalizeIndicatorInput(input);
      const result = await invoke<unknown>("calculate_indicators", normalized);
      return normalizeIndicatorResults(result, normalized);
    },
    async queryMarketHistory(request) {
      const normalized = normalizeMarketHistoryRequest(request), identity = timeline.baselineForRead().catalogResolver;
      return normalizeMarketHistoryPage(await historyQuery("MarketHistory", wireMarketHistoryRequest(normalized, identity)), normalized, identity);
    },
    async queryCurrentMinuteHistory(request) {
      const normalized = normalizeCurrentMinuteHistoryRequest(request), identity = timeline.baselineForRead().catalogResolver;
      return normalizeCurrentMinuteHistoryResponse(await historyQuery("CurrentMinuteHistory", wireCurrentMinuteHistoryRequest(normalized, identity)), normalized, identity);
    },
    async queryPersonalTradeHistory(request) {
      const normalized = normalizePersonalTradeHistoryRequest(request), identity = timeline.baselineForRead().catalogResolver;
      return normalizePersonalTradeHistoryPage(await historyQuery("PersonalTradeHistory", wirePersonalTradeHistoryRequest(normalized, identity)), normalized, identity);
    },
    async queryPersonalTradeConfirmations(beforeReceipt = null) {
      const identity = timeline.baselineForRead().catalogResolver;
      return normalizePersonalTradeConfirmations(await historyQuery("PersonalTradeConfirmations", { before_receipt: normalizeConfirmationCursor(beforeReceipt) }), identity);
    },
    async calculateIntradayAverage(input) {
      const sample = normalizeIntradayAverageInput(input);
      const cursor = timeline.captureQueryCursor();
      const result = await invoke<unknown>("calculate_intraday_average", { input: { turnover_cents: sample.turnoverCents, trade_count: sample.tradeCount, volume_shares: sample.volumeShares } });
      assertResponseCurrent(cursor.generation, "calculateIntradayAverage");
      timeline.assertQueryCursor(cursor, cursor.generation, "Tauri 均价响应属于已过期会话 generation");
      return normalizeIntradayAverageCurveResult([result], 1, [sample])[0];
    },
    async calculateIntradayAverageCurve(input) {
      const normalized = normalizeIntradayAverageCurveInput(input);
      const cursor = timeline.captureQueryCursor();
      const response = record(await invoke<unknown>("calculate_intraday_average_curve", { seriesKey: normalized.seriesKey, samples: normalized.samples.map(sample => ({ turnover_cents: sample.turnoverCents, trade_count: sample.tradeCount, volume_shares: sample.volumeShares })) }), "Tauri VWAP curve");
      assertResponseCurrent(cursor.generation, "calculateIntradayAverageCurve");
      timeline.assertQueryCursor(cursor, cursor.generation, "Tauri 均价曲线响应属于已过期会话 generation");
      exact(response, ["series_key", "results"], "Tauri VWAP curve");
      if (response.series_key !== normalized.seriesKey) throw new Error("VWAP curve 响应 series_key 与请求不匹配");
      return normalizeIntradayAverageCurveResult(response.results, normalized.samples.length, normalized.samples);
    },
  };
  if (contractOwners !== null) {
    contractOwners.set(host, {
      async subscribePaused(onUpdate, onFailure) {
        if (disposed || running) throw new Error("暂停订阅需要存活且暂停的实际owner");
        await attachConsumer(onUpdate, onFailure);
      },
      holdObserver: () => holdObserverForResync(timeline.captureGeneration()),
      staleDeliveries: () => staleContractDeliveries,
      sessionId: requireSession(), generation: () => timeline.currentGeneration(), observerLease: () => transportLease.toString(), acknowledgementsSettled: () => ackChain,
      disconnectObserver() {
        if (disposed) throw new Error("已销毁Tauri owner不能断开观察");
        channelActive = false;
        eventUnlisten?.(); eventUnlisten = null;
        failureUnlisten?.(); failureUnlisten = null;
        observationGap = true;
        deliveredGeneration = null;
      },
      async reconnectObserver() {
        if (disposed || eventUnlisten !== null || failureUnlisten !== null) throw new Error("Tauri观察重挂需要已断开且仍存活的owner");
        try { await bindObserverListeners(); }
        catch (error) {
          const errors: unknown[] = [error];
          // bindObserverListeners 可能只绑定成功其中一个监听器；上面的守卫把两者窄化成
          // null，而 TS 的控制流分析不会因 await 调用重置该窄化，于是数组元素类型退化成
          // null、可选调用再把 null 剥成 never（TS2349）。这里显式恢复真实类型
          // （UnlistenFn | null）并用显式 null 判定替代可选调用：既修类型，也避免把
          // "未绑定" 悄悄当作 "无需清理"。
          const pendingReleases: (UnlistenFn | null)[] = [eventUnlisten, failureUnlisten];
          for (const release of pendingReleases) {
            if (release === null) continue;
            try { release(); } catch (cleanup) { errors.push(cleanup); }
          }
          eventUnlisten = null; failureUnlisten = null;
          throw new AggregateError(errors, "实际Tauri观察重挂失败");
        }
      },
    });
  }
  return host;
}
