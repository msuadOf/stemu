import { readWasmTombstone } from "./wasm-tombstone.ts";
import { validateDayEndArchive } from "../save/day-end-candidate.ts";
import { decompressArchive, type InitialArchive } from "../save/quick-start.ts";
import type { FacadeSlotLayout, FacadeThreadConfiguration } from "./facade-thread-binding.ts";
import type { FacadeArenaView } from "./facade-supervisor.ts";
import type { FacadeSubstrate } from "./engine-supervisor.ts";
import { createFacadePrimaryHandshake } from "./facade-engine-handshake.ts";
import { createFacadeSharedMemory, instantiateFacadeModule, type FacadeSyncInitializer } from "./facade-wasm-module.ts";
import { parseWasmWaitAbortLayout, type WasmWaitAbortLayout } from "./wasm-wait-abort.ts";
import { parseWasmWaitDeathLayout, type WasmWaitDeathLayout } from "./wasm-wait-death.ts";

export interface FacadeEngineGlue extends FacadeSyncInitializer {
  readonly facade_slot_init_for_setup: (setup: unknown, e2eRuntimeGroups?: 2) => void;
  readonly facade_slot_init_for_restore_gzip?: (bytes: Uint8Array, e2eRuntimeGroups?: 2) => void;
  readonly facade_slot_init_for_restore_json?: (saveJson: string, e2eRuntimeGroups?: 2) => void;
  readonly clear_prepared_restore?: () => void;
  readonly facade_slot_layout: () => FacadeSlotLayout;
  readonly world_runtime_abi_version?: () => number;
  readonly init_wasm_wait?: (spinUs: number, quietUs: number, fineUs: number, coarseUs: number) => void;
  readonly wasm_wait_abort_layout?: () => unknown;
  readonly wasm_wait_death_layout?: () => unknown;
  readonly wasm_tombstone_init_primary: () => unknown;
}
interface FacadeWaitSettings {
  readonly spinUs: number;
  readonly quietUs: number;
  readonly fineUs: number;
  readonly coarseUs: number;
}
function parseRuntimeOptions(source: Record<string, unknown>): { readonly requested: boolean; readonly enabled?: boolean; readonly wait?: FacadeWaitSettings } {
  const hasOverride = Object.hasOwn(source, "runtimeOverride");
  const hasWait = Object.hasOwn(source, "waitSettings");
  if (!hasOverride) {
    if (hasWait) throw new Error("engine init waitSettings 必须与 runtimeOverride: true 同时提供");
    return { requested: false };
  }
  const runtimeOverride = source.runtimeOverride;
  if (typeof runtimeOverride !== "boolean") throw new Error("engine init runtimeOverride 必须为 boolean");
  if (runtimeOverride === false) {
    if (hasWait) throw new Error("runtimeOverride: false 不得提供 waitSettings");
    return { requested: true, enabled: false };
  }
  if (!hasWait) throw new Error("runtimeOverride: true 必须提供自有 waitSettings 字段");
  const rawWait = source.waitSettings;
  if (rawWait === null || typeof rawWait !== "object" || Array.isArray(rawWait)) {
    throw new Error("runtimeOverride: true 必须提供 waitSettings 对象");
  }
  const wait = rawWait as Record<string, unknown>;
  const keys = ["spinUs", "quietUs", "fineUs", "coarseUs"];
  if (Object.keys(wait).length !== keys.length || keys.some((key) => !Object.hasOwn(wait, key))) {
    throw new Error("waitSettings 必须且只能包含 spinUs、quietUs、fineUs、coarseUs");
  }
  const snapshot: Record<string, number> = {};
  for (const key of keys) {
    const value = wait[key];
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > 0xffff_ffff) {
      throw new Error(`waitSettings.${key} 必须为 u32`);
    }
    if ((key === "fineUs" || key === "coarseUs") && value === 0) {
      throw new Error(`waitSettings.${key} 必须大于零`);
    }
    snapshot[key] = value;
  }
  return { requested: true, enabled: true, wait: snapshot as unknown as FacadeWaitSettings };
}
interface EngineEnvironment {
  bindFacadeThreadEnvironment(input: FacadeThreadConfiguration): void;
  installFacadeSlotLayout(layout: FacadeSlotLayout): void;
  getArenaView(): FacadeArenaView;
}
/** new 使用 setup 默认拓扑，restore 消费唯一完整 X；均由 Rust 初始化 arena 并锚 clock。 */
export function createFacadeEngineInitializer(options: {
  readonly isolated: () => boolean;
  readonly ownsIncomingArchive?: boolean;
  readonly allowE2ERuntimeTopology?: boolean;
  readonly createMemory?: () => WebAssembly.Memory;
  readonly environment: EngineEnvironment;
  readonly load: (pageModule?: WebAssembly.Module) => Promise<{ readonly module: WebAssembly.Module; readonly diagnostics: boolean; readonly glue: FacadeEngineGlue }>;
  readonly onFailure: (error: unknown) => void;
}) {
  let started = false, disposed = false;
  let setup: unknown;
  let restoring = false;
  let current: FacadeSubstrate | undefined;
  let primaryAddress: number | undefined;
  let ownedPort: MessagePort | undefined;
  let clearPrepared: (() => void) | undefined;
  let handshake: ReturnType<typeof createFacadePrimaryHandshake> | undefined;
  function dispose(): void {
    if (disposed) return;
    disposed = true; current = undefined; setup = undefined;
    clearPrepared?.(); clearPrepared = undefined;
    handshake?.dispose(); handshake = undefined;
  }
  return {
    async initialize(value: unknown, pageModule?: WebAssembly.Module): Promise<FacadeSubstrate> {
      const start = performance.now();
      const trace = (message: string) => console.info("[游戏启动] Worker", Math.round(performance.now() - start), "ms", message);
      let receivedPort: MessagePort | undefined;
      try {
        if (value === null || typeof value !== "object" || Array.isArray(value)) throw new Error("engine init 必须为对象");
        const source = value as Record<string, unknown>;
        if (source.controlPort instanceof MessagePort) receivedPort = source.controlPort;
        if (started || disposed) throw new Error("engine init 重复或已 dispose；每个 Worker 只允许一次");
        started = true;
        const hasSetup = Object.hasOwn(source, "setup"), hasArchive = Object.hasOwn(source, "initialArchive");
        if (source.type !== "init" || receivedPort === undefined || hasSetup === hasArchive
          || Object.keys(source).some((key) => !["type", "setup", "initialArchive", "controlPort", "runtimeOverride", "waitSettings", "e2eRuntimeGroups"].includes(key))) {
          throw new Error("engine init 需要合法 controlPort 与互斥的唯一 setup 或 initialArchive，禁止未知字段");
        }
        const runtime = parseRuntimeOptions(source);
        let e2eRuntimeGroups: 2 | undefined;
        if (Object.hasOwn(source, "e2eRuntimeGroups")) {
          if (options.allowE2ERuntimeTopology !== true || runtime.enabled !== true || source.e2eRuntimeGroups !== 2) {
            throw new Error("双组拓扑只允许由 E2E World 以精确值 2 初始化");
          }
          e2eRuntimeGroups = 2;
        }
        handshake = createFacadePrimaryHandshake({ port: receivedPort, onFailure: (error) => { dispose(); options.onFailure(error); } });
        ownedPort = receivedPort;
        // Worker 的 MessagePort 已创建独占副本；直接调用方仍须克隆以隔离嵌套引用。
        restoring = hasArchive;
        let initialArchive: InitialArchive | null = null;
        if (hasArchive) {
          const received = (options.ownsIncomingArchive === true ? source.initialArchive : structuredClone(source.initialArchive)) as InitialArchive;
          initialArchive = "json" in received || "compressed" in received ? received : validateDayEndArchive(received);
          setup = initialArchive.setup;
        } else setup = structuredClone(source.setup);
        const isolated = options.isolated();
        if (isolated !== true) throw new Error("engine 需要 crossOriginIsolated 隔离环境");
        trace("创建共享内存");
        const memory = options.createMemory === undefined ? createFacadeSharedMemory({ isolated }) : options.createMemory();
        await handshake.registerMemory(memory);
        if (disposed) throw new Error("Memory 登记后实例已 dispose");
        options.environment.bindFacadeThreadEnvironment({ memory, role: "primary", postControl: handshake.postControl });
        trace("共享内存已登记，加载引擎模块");
        const loaded = await options.load(pageModule);
        if (disposed) throw new Error("engine 加载完成时实例已 dispose");
        trace("实例化 WASM");
        instantiateFacadeModule(loaded.glue, loaded.module, memory);
        if (typeof loaded.glue.wasm_tombstone_init_primary !== "function") throw new Error("facade glue 缺少 wasm_tombstone_init_primary");
        const primary = loaded.glue.wasm_tombstone_init_primary();
        trace("WASM 已实例化，登记线程状态");
        await handshake.registerDeath(primary);
        primaryAddress = (primary as { primary: { address: number } }).primary.address;
        if (disposed) throw new Error("DEAD 登记后实例已 dispose");
        let waitAbort: WasmWaitAbortLayout | undefined;
        let waitDeath: WasmWaitDeathLayout | undefined;
        if (runtime.requested) {
          const abiVersion = loaded.glue.world_runtime_abi_version;
          const initializeWait = runtime.enabled ? loaded.glue.init_wasm_wait : undefined;
          const abortLayout = runtime.enabled ? loaded.glue.wasm_wait_abort_layout : undefined;
          const deathLayout = runtime.enabled ? loaded.glue.wasm_wait_death_layout : undefined;
          const missing = typeof abiVersion !== "function" ? "world_runtime_abi_version"
            : runtime.enabled && typeof initializeWait !== "function" ? "init_wasm_wait"
            : runtime.enabled && typeof abortLayout !== "function" ? "wasm_wait_abort_layout"
            : runtime.enabled && typeof deathLayout !== "function" ? "wasm_wait_death_layout" : undefined;
          if (missing !== undefined) throw Object.assign(new Error(`facade glue 缺少 runtime initializer: ${missing}`), {
            code: "WASM_RUNTIME_NOT_READY", where: "facade-engine-initialize.runtime", context: { operation: missing },
          });
          if (typeof abiVersion !== "function") throw new Error("已校验的 World ABI getter 状态丢失");
          const version = abiVersion.call(loaded.glue);
          if (version !== 1) throw Object.assign(new Error(`不支持的 World ABI 版本：${String(version)}`), {
            code: "WASM_RUNTIME_NOT_READY", where: "facade-engine-initialize.runtime", context: { operation: "world_runtime_abi_version" },
          });
          if (runtime.enabled) {
            const wait = runtime.wait;
            if (wait === undefined || typeof initializeWait !== "function") {
              throw new Error("已校验的 runtime initializer 状态丢失");
            }
            initializeWait.call(loaded.glue, wait.spinUs, wait.quietUs, wait.fineUs, wait.coarseUs);
            if (typeof abortLayout !== "function") throw new Error("已校验的 abort layout getter 状态丢失");
            waitAbort = parseWasmWaitAbortLayout(abortLayout.call(loaded.glue), memory);
            if (typeof deathLayout !== "function") throw new Error("已校验的 death layout getter 状态丢失");
            waitDeath = parseWasmWaitDeathLayout(deathLayout.call(loaded.glue), memory);
          }
        }
        if (!restoring) trace("正在创建市场配置");
        if (initialArchive !== null) {
          const initializeRestore = loaded.glue.facade_slot_init_for_restore_json;
          if (typeof initializeRestore !== "function") throw Object.assign(new Error("facade glue 缺少 String restore topology initializer"), {
            code: "WASM_RESTORE_TOPOLOGY_NOT_READY", where: "facade-engine-initialize.initial-archive", context: { operation: "restore" },
          });
          const clear = loaded.glue.clear_prepared_restore;
          if (typeof clear !== "function") throw new Error("facade glue 缺少初始档释放接口");
          clearPrepared = clear;
          const initializeGzip = loaded.glue.facade_slot_init_for_restore_gzip;
          if ("compressed" in initialArchive && initializeGzip) {
            trace("正在读取日终存档压缩数据");
            const bytes = new Uint8Array(await initialArchive.compressed.arrayBuffer());
            if (disposed) throw new Error("读取存档后实例已 dispose");
            trace("正在由 Rust 流式解压并恢复日终存档");
            initializeGzip(bytes, e2eRuntimeGroups);
          } else {
            // 旧版 glue 只接受 JSON，导入的明文档也走原入口。
            const archive = "compressed" in initialArchive ? await decompressArchive(initialArchive.compressed)
              : "json" in initialArchive ? initialArchive.json : JSON.stringify(initialArchive);
            if (disposed) throw new Error("日终存档解压后实例已 dispose");
            trace("正在向 Rust 传入日终存档");
            if (e2eRuntimeGroups === undefined) initializeRestore(archive);
            else initializeRestore(archive, e2eRuntimeGroups);
          }
        } else if (e2eRuntimeGroups === undefined) loaded.glue.facade_slot_init_for_setup(setup);
        else loaded.glue.facade_slot_init_for_setup(setup, e2eRuntimeGroups);
        const layout = loaded.glue.facade_slot_layout();
        options.environment.installFacadeSlotLayout(layout); options.environment.getArenaView();
        const candidate = Object.freeze({ module: loaded.module, memory, layout, diagnostics: loaded.diagnostics });
        trace("等待控制线程确认配置");
        await handshake.configure(candidate, waitAbort, waitDeath);
        if (disposed) throw new Error("engine configured 到达时实例已 dispose");
        trace("控制线程已确认配置");
        current = candidate;
        return candidate;
      } catch (error) {
        if (receivedPort !== undefined && receivedPort !== ownedPort) receivedPort.close();
        dispose(); throw error;
      }
    },
    crashContext() {
      if (!current || primaryAddress === undefined) return {};
      const { memory } = current;
      const memoryBytes = memory.buffer.byteLength;
      try {
        return { memoryBytes, tombstone: readWasmTombstone(memory, primaryAddress, 0) };
      } catch (error) {
        return { memoryBytes, tombstoneReadError: String(error) };
      }
    },
    requireConfigured(): { readonly substrate: FacadeSubstrate; readonly setup: unknown; readonly restoring: boolean } {
      if (disposed || current === undefined || handshake === undefined) throw new Error("engine 尚未 configured 或已 dispose");
      handshake.assertConfigured(); return { substrate: current, setup, restoring };
    },
    dispose,
  };
}
