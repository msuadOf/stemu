import { bindProductPool } from "./host-clock-env.ts";
import type { FacadeControlMessage } from "./facade-thread-binding.ts";
import type { FacadeSubstrate } from "./primary-supervisor.ts";
import { parseFacadePrimaryConfigured } from "./facade-primary-protocol.ts";
import type { WasmWaitAbortLayout } from "./wasm-wait-abort.ts";
import type { WasmWaitDeathLayout } from "./wasm-wait-death.ts";

/** 只在 primary 初始化期等一次主线程确认；运行期 spawn/join 不依赖 JS 收件。 */
export function createFacadePrimaryHandshake(options: { readonly port: MessagePort; readonly onFailure: (error: unknown) => void; }) {
  const { port, onFailure } = options;
  let poolMemory: WebAssembly.Memory | undefined;
  let started = false, configured = false, poolConfigured = false, closed = false;
  let memoryStarted = false, memoryRegistered = false;
  let deathStarted = false, deathRegistered = false;
  let resolve: (() => void) | undefined, reject: ((error: unknown) => void) | undefined;
  function close(): void {
    if (closed) return;
    closed = true; configured = false; poolConfigured = false;
    port.removeEventListener("message", receive); port.removeEventListener("messageerror", messageError); port.close();
  }
  function fail(error: unknown): void {
    if (closed) return;
    const pending = reject; resolve = undefined; reject = undefined;
    close();
    if (pending !== undefined) pending(error); else onFailure(error);
  }
  function receive(event: MessageEvent<unknown>): void {
    if (closed) return;
    try {
      const value: unknown = event.data;
      if (value !== null && typeof value === "object" && (value as Record<string, unknown>).type === "facadePrimaryMemoryRegistered") {
        const source = value as Record<string, unknown>;
        if (!memoryStarted || memoryRegistered || started || Object.keys(source).sort().join(",") !== "allocationId,type" || source.allocationId !== 1) throw new Error("Memory 登记确认提前、重复或身份错误");
        memoryRegistered = true;
        const done = resolve; resolve = undefined; reject = undefined; done?.();
        return;
      }
      if (value !== null && typeof value === "object" && (value as Record<string, unknown>).type === "facadePrimaryDeathRegistered") {
        const source = value as Record<string, unknown>;
        if (!deathStarted || deathRegistered || started || Object.keys(source).sort().join(",") !== "allocationId,type" || source.allocationId !== 1) throw new Error("primary DEATH 登记确认提前、重复或身份错误");
        deathRegistered = true;
        const done = resolve; resolve = undefined; reject = undefined; done?.();
        return;
      }
      const reply = parseFacadePrimaryConfigured(event.data);
      if (!started || configured) throw new Error("facadePrimaryConfigured 提前或重复发送");
      if (reply.pool) {
        if (!poolMemory) throw new Error("R+C 配置缺少已登记 Memory");
        bindProductPool({ ...reply.pool, memory: poolMemory, origin: performance.timeOrigin }, reply.pool.port);
        poolConfigured = true;
      }
      configured = true;
      const done = resolve; resolve = undefined; reject = undefined; done?.();
    } catch (error) { fail(error); }
  }
  function messageError(): void { fail(new Error("primary 控制端 messageerror")); }
  port.addEventListener("message", receive); port.addEventListener("messageerror", messageError); port.start();
  function assertConfigured(): void {
    if (!configured || closed) throw new Error("primary 尚未 configured 或控制端已关闭");
  }
  return {
    registerMemory(memory: WebAssembly.Memory): Promise<void> {
      if (memoryStarted || started || closed) throw new Error("primary Memory 只允许登记一次");
      memoryStarted = true;
      return new Promise<void>((done, failed) => {
        resolve = done; reject = failed;
        try { port.postMessage({ type: "facadePrimaryMemory", allocationId: 1, memory }); }
        catch (error) { fail(error); }
      });
    },
    registerDeath(primary: unknown): Promise<void> {
      if (!memoryRegistered || deathStarted || started || closed) throw new Error("primary DEATH 只允许在 Memory 登记后登记一次");
      deathStarted = true;
      return new Promise<void>((done, failed) => {
        resolve = done; reject = failed;
        try { port.postMessage({ type: "facadePrimaryDeath", allocationId: 1, primary }); }
        catch (error) { fail(error); }
      });
    },
    configure(substrate: FacadeSubstrate, waitAbort?: WasmWaitAbortLayout, waitDeath?: WasmWaitDeathLayout): Promise<void> {
      if (started || closed) throw new Error("primary substrate 只允许发送一次");
      if (memoryStarted && !memoryRegistered) throw new Error("primary Memory 尚未由主侧确认");
      if (deathStarted && !deathRegistered) throw new Error("primary DEATH 尚未由主侧确认");
      poolMemory = substrate.memory;
      started = true;
      return new Promise<void>((done, failed) => {
        resolve = done; reject = failed;
        try {
          // 已登记 Memory 时不再跨消息 clone wrapper；控制端阶段就是一次分配权威。
          port.postMessage(memoryRegistered
            ? { type: "facadePrimaryConfiguration", allocationId: 1, module: substrate.module, layout: substrate.layout, diagnostics: substrate.diagnostics, ...(waitAbort === undefined ? {} : { waitAbort }), ...(waitDeath === undefined ? {} : { waitDeath }) }
            : { type: "facadePrimarySubstrate", ...substrate });
        }
        catch (error) { fail(error); }
      });
    },
    assertConfigured,
    assertPoolConfigured(): void {
      if (!configured || closed) throw new Error("primary 尚未 configured，poolReady 证明不可用");
      if (!poolConfigured) throw new Error("primary 尚未配置 R+C pool，不能发布 poolReady");
    },
    postControl(message: FacadeControlMessage): void { assertConfigured(); port.postMessage(message); },
    dispose(): void {
      if (closed) return;
      const pending = reject; reject = undefined; resolve = undefined; close(); pending?.(new Error("primary 初始化已 dispose"));
    },
  };
}
