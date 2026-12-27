import { preSimulate } from "./pre-simulation.ts";
import { setSpeed, store } from "../store/store.ts";
import { useEffect, type MutableRefObject } from "react";
import type { HostTransitionOutcome, SessionHostAdapter } from "../host/session-host-adapter.ts";
import type { DeliveryMode, EngineHost } from "../host/engine-host.ts";
import type { HostFailure, HostUpdate } from "../host/host-update.ts";
import { createProtocolUpdate } from "../host/host-update.ts";
import type { WorkerE2EHost } from "../host/worker-host.ts";
import type { StartupTarget } from "../host/startup-policy.ts";
import { DEFAULT_SEED } from "../config/defaults.ts";
import { createNewSessionSeed } from "../config/session-seed.ts";
import type { SessionSetup } from "../types/engine.ts";
import { AutoOrderManager } from "../components/auto-order-manager.ts";
import type { IndicatorCalculator } from "../components/indicator-results.ts";
import type { PlayerOrderRefreshGate } from "../components/player-orders.ts";
import type { InitialArchive } from "../save/quick-start.ts";
import type { StrictSaveEnvelope } from "../save/schema/root.ts";
import { validateDayEndArchive } from "../save/day-end-candidate.ts";
import type { InitialSaveSource, SessionReplacementGate } from "../save/session-replacement.ts";
import type { DayEndPersistence } from "../save/day-end-persistence.ts";
import type { InitialAllocation } from "../host/initial-allocation.ts";
import { stepOnceAcrossCivilBoundaryForE2E } from "./e2e-tick-stepping.ts";

export interface SessionHostLifecyclePorts {
  hostRef: MutableRefObject<EngineHost | null>;
  hostSession: SessionHostAdapter;
  initialSaveSourceRef: MutableRefObject<InitialSaveSource<InitialArchive>>;
  dayEndPersistenceRef: MutableRefObject<DayEndPersistence>;
  autoOrderMgrRef: MutableRefObject<AutoOrderManager | null>;
  sessionReplacementGateRef: MutableRefObject<SessionReplacementGate>;
  saveSelectionGenerationRef: MutableRefObject<number>;
  playerOrderRefreshGateRef: MutableRefObject<PlayerOrderRefreshGate>;
  hostUpdateRef: MutableRefObject<(update: HostUpdate) => void | boolean>;
  fatalHostErrorRef: MutableRefObject<(failure: string | HostFailure) => void>;
  startupTarget: StartupTarget;
  sessionSetup: SessionSetup;
  preSimulationDays?: number;
  setInitializationCommitting?(value: boolean): void;
  speed: number;
  pauseAfterClose: boolean;
  pauseBeforeOpen: boolean;
  TRADING_E2E_MODE: boolean;
  malformedProtocolFixture(): boolean;
  setIndicatorCalculator(calculator: IndicatorCalculator): () => void;
  connectProtocol(host: EngineHost): void;
  disconnectProtocol(): void;
  onSpawnFailure(failure: HostFailure): void;
  createSeed?(): bigint;
  isDocumentHidden(): boolean;
  getQuickArchive(): { load(): Promise<StrictSaveEnvelope | null> };
  setActiveSetup(setup: SessionSetup): void;
  configureMarketTiming(setup: SessionSetup): void;
  setStartDateDraft(date: string): void;
  setFloatAllocationDraft(allocation: SessionSetup["float_allocation"]): void;
  setInitialAllocation(allocation: InitialAllocation | null): void;
  setDeliveryModes(modes: readonly DeliveryMode[]): void;
  setDeliveryModeState(mode: DeliveryMode | null): void;
  setStartupProgress(message: string): void;
  setNotice(notice: string): void;
  pendingSessionNoticeRef: MutableRefObject<string | null>;
  setReady(ready: boolean): void;
  setError(error: string | HostFailure): void;
  onRunning(running: boolean): void;
  onAutoTriggered(id: string): void;
}

// 创建者的初始控制只随本次明确创建授权一次。按选择对象记忆，不保留凭据引用。
const initializedSharedMarkets = new WeakSet<object>();

/** 单次 effect 的资源 owner；hostRef 只是 AppShell 借用的当前宿主别名。 */
export function createSessionHostLifecycle(ports: SessionHostLifecyclePorts) {
  const {
    hostRef, initialSaveSourceRef, dayEndPersistenceRef, autoOrderMgrRef, sessionReplacementGateRef,
    saveSelectionGenerationRef, playerOrderRefreshGateRef, startupTarget, sessionSetup, speed, pauseAfterClose,
    pauseBeforeOpen, TRADING_E2E_MODE, setIndicatorCalculator, setActiveSetup, configureMarketTiming, setStartDateDraft,
    setFloatAllocationDraft, setInitialAllocation, setDeliveryModes, setDeliveryModeState, setNotice, pendingSessionNoticeRef, setReady, setError,
    hostUpdateRef, fatalHostErrorRef, connectProtocol, disconnectProtocol, hostSession,
    isDocumentHidden, getQuickArchive, onRunning, onAutoTriggered, malformedProtocolFixture,
    createSeed = createNewSessionSeed,
  } = ports;
  let cancelled = false;
  let committing = false;
  let ownedHost: EngineHost | null = null;
  let unsetIndicatorCalculator: (() => void) | null = null;
  let releasingHost = Promise.resolve();
  let started = false, predecessorSettled = false, createPending = false, ending = false;
  let ownerEntered = false, sharedCleanupDone = false, blockedByPredecessor = false;
  let releases = 0;
  let outcome: HostTransitionOutcome = { kind: "released" };
  let finishTransition: ((value: HostTransitionOutcome) => void) | undefined;
  let teardownTask: Promise<void> | undefined;
  let closingTransportHost: EngineHost | null = null;
  const publishReleased = () => {
    if (!ending || !predecessorSettled || createPending || releases !== 0 || (ownedHost !== null && outcome.kind !== "failed")) return;
    finishTransition?.(outcome); finishTransition = undefined;
  };
  const releaseOwnedHost = async () => {
    releases++;
    const transportHost = ownedHost;
    if (transportHost !== null) closingTransportHost = transportHost;
    try {
      let hostReleaseFailure: { error: unknown } | undefined;
      const recordCleanupFailure = (error: unknown) => {
        hostReleaseFailure = { error: hostReleaseFailure === undefined ? error : new AggregateError([hostReleaseFailure.error, error], "多个宿主资源清理失败") };
      };
      // 一项 UI registration 解绑失败也不能越过真实宿主终结；各项错误仍原样报告。
      if (ownerEntered && !sharedCleanupDone) {
        sharedCleanupDone = true;
        try { unsetIndicatorCalculator?.(); } catch (error) { recordCleanupFailure(error); }
        unsetIndicatorCalculator = null;
        if (hostRef.current === ownedHost) hostRef.current = null;
        try { disconnectProtocol(); } catch (error) { recordCleanupFailure(error); }
        try { autoOrderMgrRef.current?.clear(); } catch (error) { recordCleanupFailure(error); }
        autoOrderMgrRef.current = null;
      }
      const host = ownedHost;
      ownedHost = null;
      try {
        if (host) {
          try {
            const preparing = hostSession.beforeDispose(host);
            if (preparing !== undefined) await preparing;
          } catch (error) { recordCleanupFailure(error); }
          releasingHost = host.dispose();
        }
        await releasingHost;
      } catch (error) {
        hostReleaseFailure = { error: hostReleaseFailure === undefined ? error : new AggregateError([hostReleaseFailure.error, error], "停止宿主与释放资源均失败") };
      }
      // 未结束的 create 仍可能晚到一个 host；该次 cleanup 不提前确认 Memory 释放。
      try {
        if (!createPending) {
          const finishing = hostSession.finishRelease();
          if (finishing !== undefined) await finishing;
        }
      } catch (error) {
        if (hostReleaseFailure !== undefined) throw new AggregateError([hostReleaseFailure.error, error], "宿主释放与 Memory 终结回执均失败");
        throw error;
      }
      if (hostReleaseFailure !== undefined) throw hostReleaseFailure.error;
    } catch (error) {
      if (outcome.kind === "released") outcome = { kind: "failed", error };
      throw error;
    } finally {
      if (transportHost !== null && closingTransportHost === transportHost) closingTransportHost = null;
      releases--; publishReleased();
    }
  };
  const sharedMarket = startupTarget.kind === "remote" ? startupTarget.market : undefined;
  const stopCurrentSession = () => {
    if (committing) return Promise.reject(new Error("正在提交预模拟存档，请在完成后返回启动页"));
    if (teardownTask !== undefined) return teardownTask;
    ending = true;
    if (ownedHost !== null) closingTransportHost = ownedHost;
    cancelled = true;
    if (ownerEntered) {
      saveSelectionGenerationRef.current += 1;
      sessionReplacementGateRef.current.invalidate();
      playerOrderRefreshGateRef.current.invalidate();
    }
    teardownTask = (async () => {
      let stopFailure: { readonly error: unknown } | null = null;
      try {
        const stopping = ownedHost === null ? undefined : hostSession.stopBeforeRelease(ownedHost);
        if (stopping !== undefined) await stopping;
      } catch (failure) {
        stopFailure = { error: failure };
        if (outcome.kind === "released") outcome = { kind: "failed", error: failure };
      }
      try { await releaseOwnedHost(); } catch (failure) {
        if (stopFailure !== null) throw new AggregateError([stopFailure.error, failure], "停止宿主与释放资源均失败");
        throw failure;
      }
      if (stopFailure !== null) throw stopFailure.error;
    })();
    return teardownTask;
  };
  const playerOrderRefreshGate = playerOrderRefreshGateRef.current;
  const start = async () => {
    if (started) throw new Error("同一 lifecycle 只允许 start 一次");
    started = true;
    const predecessor = hostSession.hostTransitionRef.current;
    hostSession.hostTransitionRef.current = new Promise((resolve) => { finishTransition = resolve; });
    try {
      let previous: HostTransitionOutcome;
      try { previous = await predecessor; }
      catch (error) {
        predecessorSettled = true; blockedByPredecessor = true; outcome = { kind: "failed", error };
        throw error;
      }
      predecessorSettled = true;
      if (previous.kind === "failed") { outcome = previous; blockedByPredecessor = true; ending = true; throw previous.error; }
      if (cancelled) return;
      ownerEntered = true;
      setInitialAllocation(null);
      hostSession.checkEnvironment();
      if (sharedMarket === undefined) ports.setStartupProgress("正在读取本地进度");
      const initialSlot = sharedMarket !== undefined ? null : await initialSaveSourceRef.current.read(async () => {
        if (TRADING_E2E_MODE) return null;
        if (hostSession.readQuickStart) return hostSession.readQuickStart();
        const slot = await getQuickArchive().load();
        return slot === null ? null : validateDayEndArchive(slot);
      });
      if (cancelled) return;
      const setup = sharedMarket?.context.setup ?? (initialSlot === null ? sessionSetup : initialSlot.setup);
      const seed = sharedMarket !== undefined ? BigInt(sharedMarket.context.seed)
        : initialSlot === null ? (TRADING_E2E_MODE ? DEFAULT_SEED : createSeed()) : BigInt(initialSlot.seed);
      if (hostSession.admit !== undefined) {
        await dayEndPersistenceRef.current.idle();
        if (cancelled) return;
        hostSession.admit();
      }
      // 此 sink 属于本次 lifecycle；构造期尚无 hostRef，也必须立即交付。
      createPending = true;
      let host: EngineHost;
      try {
        const onSpawnFailure = (failure: HostFailure) => { if (!cancelled) ports.onSpawnFailure(failure); };
        const onInitializationProgress = (message: string) => { if (!cancelled) ports.setStartupProgress(message); };
        host = await hostSession.createHost({ setup, seed, archive: initialSlot }, onSpawnFailure, onInitializationProgress);
      } finally { createPending = false; }
      ownedHost = host;
      if (cancelled) {
        // React StrictMode 会执行一次探测性挂载；异步创建完成后必须停掉该宿主，避免泄漏 Worker/线程池。
        await releaseOwnedHost();
        return;
      }
      if (initialSlot !== null && hostSession.loadArchive !== undefined) {
        if ("json" in initialSlot || "compressed" in initialSlot) throw new Error("当前宿主不支持直接恢复快速槽 JSON");
        ports.setStartupProgress("正在恢复日终存档");
        await hostSession.loadArchive(host, initialSlot);
      }
      if (cancelled) return;
      const days = startupTarget.kind === "wasm" && initialSlot === null ? (ports.preSimulationDays ?? 0) : 0;
      const existingSharedMarket = sharedMarket !== undefined && (!sharedMarket.created || initializedSharedMarkets.has(sharedMarket));
      if (initialSlot === null && !existingSharedMarket) {
        const allocation = await host.initialAllocation();
        if (cancelled) return;
        setInitialAllocation(allocation);
      }
      ports.setStartupProgress("正在同步行情和账户");
      setActiveSetup(setup);
      configureMarketTiming(setup);
      setStartDateDraft(setup.start_date);
      setFloatAllocationDraft(setup.float_allocation);
      hostRef.current = host;
      unsetIndicatorCalculator = setIndicatorCalculator(host.calculateIndicators);
      connectProtocol(host);
      const supportedDeliveryModes = host.capabilities.deliveryModes;
      setDeliveryModes(supportedDeliveryModes);
      if (supportedDeliveryModes.length > 0) {
        if (!host.getDeliveryMode || !host.setDeliveryMode) {
          throw new Error("宿主声明支持刷新模式，但没有提供对应的读取或切换接口");
        }
        const supportedDeliveryMode = host.getDeliveryMode();
        if (!supportedDeliveryModes.includes(supportedDeliveryMode)) {
          throw new Error(`宿主当前刷新模式 ${supportedDeliveryMode} 不在其能力声明中`);
        }
        setDeliveryModeState(supportedDeliveryMode);
      } else {
        setDeliveryModeState(null);
      }
      // 初始化 AutoOrderManager
      autoOrderMgrRef.current = new AutoOrderManager(async (intent) => {
        const currentHost = hostRef.current;
        if (!currentHost) throw new Error("游戏引擎尚未就绪");
        await currentHost.submitIntent(intent);
      }, (id) => { if (!cancelled) onAutoTriggered(id); }, (_id, submitError) => {
        if (!cancelled) setNotice(`条件单提交失败：${submitError instanceof Error ? submitError.message : String(submitError)}`);
      });
      // 已存在的共享市场只订阅其权威状态，不能把本地速度、暂停偏好或运行状态写回。
      if (!existingSharedMarket && days === 0) {
        if (sharedMarket !== undefined) initializedSharedMarkets.add(sharedMarket);
        await host.setSpeed(speed);
        if (cancelled) return;
        await host.setPausePreferences({ pause_after_close: pauseAfterClose, pause_before_open: pauseBeforeOpen });
        if (cancelled) return;
      }
      const onUpdate = (update: HostUpdate) => {
        // 关闭旧宿主时仍须 ACK 已在途的 transport；取消的 UI 不再消费任何旧消息。
        if (closingTransportHost === host && (update.type === "baseline" || update.type === "protocol")) return true;
        return !cancelled && host === hostRef.current ? hostUpdateRef.current(update) : false;
      };
      const onFatalError = (failure: HostFailure) => {
        if (!cancelled && host === hostRef.current) fatalHostErrorRef.current(failure);
      };
      if (existingSharedMarket) {
        if (!("subscribeUpdates" in host) || typeof host.subscribeUpdates !== "function") {
          throw new Error("远程共享市场宿主不支持独立读取订阅");
        }
        await host.subscribeUpdates(onUpdate, onFatalError);
        if (cancelled) return;
        // 活跃市场先安装 baseline 与增量消费者，再发起额外读取。
        const allocation = await host.initialAllocation();
        if (cancelled) return;
        setInitialAllocation(allocation);
      } else if (days > 0) {
        const date = await preSimulate(host, {
          committing(value) {
            committing = value;
            if (!cancelled) ports.setInitializationCommitting?.(value);
          },
          days, speed, preferences: { pause_after_close: pauseAfterClose, pause_before_open: pauseBeforeOpen },
          onUpdate, onFatal: onFatalError, cancelled: () => cancelled, hidden: isDocumentHidden, progress: ports.setStartupProgress,
        });
        if (date === null || cancelled) return;
        pendingSessionNoticeRef.current = `全量初始化完成，已模拟 ${days} 个交易日，当前为 ${date} 盘前，点击继续开始交易`;
      } else {
        await host.start(onUpdate, onFatalError);
      }
      if (cancelled) return;
      if (TRADING_E2E_MODE) {
        const controlledHost = host as EngineHost & Partial<WorkerE2EHost>;
        const waitCheckpointIdle = controlledHost.waitCheckpointIdle?.bind(controlledHost);
        if (!waitCheckpointIdle || typeof controlledHost.stepOnceForE2E !== "function" || typeof controlledHost.endCivilForE2E !== "function") {
          throw new Error("交易 E2E 模式需要本地 Worker 单步、归档等待与显式日界能力");
        }
        let controlledTick = host.tick();
        window.__STOCK_GAME_E2E__ = {
          async pause() {
            await host.stop();
            if (cancelled || host !== hostRef.current) return;
            onRunning(false);
          },
          async exportDayEnd() {
            await waitCheckpointIdle();
            return host.save();
          },
          async advanceToTick(target) {
            if (!Number.isSafeInteger(target) || target < controlledTick) {
              throw new Error(`E2E target tick ${target} is before current tick ${controlledTick}`);
            }
            while (controlledTick < target) {
              controlledTick = await stepOnceAcrossCivilBoundaryForE2E({
                stepOnceForE2E: () => controlledHost.stepOnceForE2E!(),
                waitCheckpointIdle,
                endCivilForE2E: () => controlledHost.endCivilForE2E!(),
              });
            }
            return controlledTick;
          },
          snapshot: () => {
            const snapshot = store.getState().snapshot.snapshot;
            if (snapshot === null) throw new Error("E2E 实时快照尚未由当前会话交付");
            return snapshot;
          },
        };
      }
      if (malformedProtocolFixture()) {
        queueMicrotask(() => hostUpdateRef.current(createProtocolUpdate("1", { Malformed: {} })));
      }
      // 初始化是异步的：页面可能已在宿主创建期间转入后台，而当时的
      // visibilitychange 监听器还拿不到 host。就绪后必须补做一次同步，
      // 避免隐藏页持续以 720x/最快占满 CPU。
      if (sharedMarket === undefined && days === 0 && isDocumentHidden()) await host.stop();
      if (cancelled) return;
      if (TRADING_E2E_MODE) {
        await host.stop();
        if (cancelled) return;
        onRunning(false);
      } else if (existingSharedMarket) {
        const metrics = await host.readSpeedMetrics();
        if (cancelled) return;
        const authoritativeSpeed = metrics.requested.mode === "fastest" ? Infinity : metrics.requested.multiplier;
        store.dispatch(setSpeed(authoritativeSpeed));
        onRunning(metrics.running);
      } else {
        onRunning(days === 0);
      }
      if (!cancelled) {
        if (sharedMarket === undefined) initialSaveSourceRef.current.complete();
        if (initialSlot !== null) setNotice(`已读档（第 ${host.day() + 1} 个交易日）`);
        ports.setStartupProgress("市场会话已就绪");
        setReady(true);
        const pendingSessionNotice = pendingSessionNoticeRef.current;
        if (pendingSessionNotice !== null) {
          pendingSessionNoticeRef.current = null;
          setNotice(pendingSessionNotice);
        }
      }
    } catch (e) {
      if (cancelled) {
        setNotice(`已结束会话的启动或资源释放失败：${e instanceof Error ? e.message : String(e)}；请反馈此错误。`);
        try { await releaseOwnedHost(); } catch (error) { setNotice(`旧会话 Memory 释放未确认：${error instanceof Error ? error.message : String(error)}；请反馈此错误。`); }
      }
      if (!cancelled) {
        pendingSessionNoticeRef.current = null;
        try { await releaseOwnedHost(); } catch (cleanupFailure) {
          setNotice(`初始化资源释放失败：${cleanupFailure instanceof Error ? cleanupFailure.message : String(cleanupFailure)}；请反馈此错误。`);
        }
        onRunning(false);
        setError(blockedByPredecessor ? {
          code: "HOST_PREVIOUS_RELEASE_FAILED", where: "session-host-lifecycle.predecessor",
          message: "上一宿主资源释放失败，禁止创建下一宿主；请保留详情反馈并重新打开应用。",
          cause: e, recoverable: false, recoveryActions: ["复制错误详情反馈", "重新打开应用"],
        } : hostSession.describeStartupFailure(e));
      }
      ending = true;
    } finally { publishReleased(); }
  };
  const dispose = () => {
    if (teardownTask !== undefined) return teardownTask;
    ending = true;
    if (ownedHost !== null) closingTransportHost = ownedHost;
    cancelled = true;
    if (ownerEntered) {
      dayEndPersistenceRef.current.invalidate();
      saveSelectionGenerationRef.current += 1;
      sessionReplacementGateRef.current.invalidate();
      if (TRADING_E2E_MODE) delete window.__STOCK_GAME_E2E__;
      playerOrderRefreshGate.invalidate();
    }
    teardownTask = releaseOwnedHost();
    return teardownTask;
  };
  return { start, stopCurrentSession, releaseOwnedHost, dispose };
}
export interface SessionHostPlatform {
  createHostSession(target: StartupTarget): SessionHostAdapter;
  isDocumentHidden(): boolean;
}

interface Options extends Omit<SessionHostLifecyclePorts, "hostSession" | "isDocumentHidden"> {
  platform: SessionHostPlatform;
  stopStartupRef: MutableRefObject<() => Promise<void>>;
  returningToStartupRef: MutableRefObject<boolean>;
  pausePreferencesReady: boolean;
  setHostBaselineReady(ready: boolean): void;
  refreshPlayerOrders(): Promise<void>;
}

export function useSessionHostLifecycle(options: Options): void {
  const { sessionSetup, startupTarget, pausePreferencesReady, refreshPlayerOrders, setIndicatorCalculator } = options;
  useEffect(() => {
    const lifecycle = createSessionHostLifecycle({ ...options,
      hostSession: options.platform.createHostSession(startupTarget),
      isDocumentHidden: options.platform.isDocumentHidden,
    });
    options.stopStartupRef.current = lifecycle.stopCurrentSession;
    if (!pausePreferencesReady || options.returningToStartupRef.current) return undefined;
    options.setHostBaselineReady(false);
    void lifecycle.start();
    return () => {
      void lifecycle.dispose().catch((failure) => options.setError(`释放宿主失败：${failure instanceof Error ? failure.message : String(failure)}；请反馈此错误。`));
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionSetup, startupTarget, pausePreferencesReady, refreshPlayerOrders, setIndicatorCalculator]);
}
