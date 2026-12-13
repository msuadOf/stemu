import { readDesktopStartupSave } from "./startup-save-storage.ts";
import { createSessionHostAdapter } from "./session-host-adapter.ts";
import { prepareDocumentWasmRestoreCapability } from "./wasm-restore-capability-source.ts";
import { getDocumentWasmMemoryOwner, type WasmMemoryAdmissionTicket } from "./wasm-document-memory-owner.ts";
import { createTauriHost } from "./tauri-host.ts";
import { attachRemoteHost } from "./remote-host.ts";
import { createWorkerHost } from "./worker-host.ts";
import { parseWasmRuntimeOptions } from "./wasm-runtime-options.ts";
import { assertWasmEnvironment, browserWasmEnvironment, isDesktopShell, resolveStartupTarget, type StartupTarget } from "./startup-policy.ts";
import type { EngineHost } from "./engine-host.ts";
import type { HostFailure } from "./host-update.ts";
import type { SessionSetup } from "../types/engine.ts";
import type { StrictSaveEnvelope } from "../save/schema/root.ts";

export interface SessionRestorePolicy {
  readonly mode: "replace" | "in-place";
  readonly synchronizeOnFailure: boolean;
}

export function sessionRestorePolicy(target: StartupTarget): SessionRestorePolicy {
  return target.kind === "wasm" ? { mode: "replace", synchronizeOnFailure: false } : { mode: "in-place", synchronizeOnFailure: true };
}

export function createSessionStartup(tradingE2EMode: boolean) {
  return {
    restorePolicy: sessionRestorePolicy,
    startupArchiveReader: (target: StartupTarget) => target.kind === "tauri" ? readDesktopStartupSave : undefined,
    selectTarget: (mode: string, remoteAddress: string) =>
      resolveStartupTarget(mode, remoteAddress, isDesktopShell(window), browserWasmEnvironment),
    createHostSession(target: StartupTarget) {
      const owner = getDocumentWasmMemoryOwner(document);
      return createSessionHostAdapter({
        target,
        hostTransitionRef: owner.hostTransitionRef,
        memoryOwner: owner,
        createHost: (setup, seed, target, onSpawnFailure, archive, ticket, onProgress) =>
          createSessionHost(setup, seed, target, tradingE2EMode, onSpawnFailure, archive, ticket, onProgress),
        async prepareWasmRestoreCapability() {
          const runtime = parseWasmRuntimeOptions(window.location.search);
          await prepareDocumentWasmRestoreCapability(document, { runtimeOverride: runtime.runtimeOverride });
        },
        checkWasmEnvironment: () => assertWasmEnvironment(browserWasmEnvironment()),
      });
    },
    isDocumentHidden: () => document.hidden,
  };
}

export function createSessionHost(setup: SessionSetup, seed: bigint, startupTarget: StartupTarget, tradingE2EMode: boolean, onSpawnFailure: (failure: HostFailure) => void, initialArchive: StrictSaveEnvelope | null, memoryAdmissionTicket?: WasmMemoryAdmissionTicket, onInitializationProgress?: (message: string) => void): Promise<EngineHost> {
  if (startupTarget.kind === "tauri") return createTauriHost(setup, seed);
  if (startupTarget.kind === "remote") {
    if (startupTarget.market === undefined) throw new Error("远程市场尚未登录或选定");
    return attachRemoteHost(startupTarget.baseUrl, startupTarget.market.token, startupTarget.market.context);
  }
  let wasmRuntimeOptions;
  try { wasmRuntimeOptions = parseWasmRuntimeOptions(window.location.search); }
  catch (error) {
    // query 校验尚未调用 Worker 工厂，只有这里能明确证明本票据没有启动分配。
    try { memoryAdmissionTicket?.registerRelease(Promise.resolve({ kind: "not-allocated" })); }
    catch (registrationError) {
      throw new AggregateError([error, registrationError], `WASM runtime query 校验失败：${error instanceof Error ? error.message : String(error)}；零分配回执登记也失败：${registrationError instanceof Error ? registrationError.message : String(registrationError)}`);
    }
    throw error;
  }
  const options = { enableE2EStepping: tradingE2EMode, onSpawnFailure, initialArchive, memoryAdmissionTicket, onInitializationProgress, ...wasmRuntimeOptions };
  return createWorkerHost(setup, seed, options);
}
