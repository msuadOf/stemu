import type { EngineHost } from "./engine-host.ts";
import type { HostFailure } from "./host-update.ts";
import { fatalDesktopInitializationMessage, fatalRemoteInitializationMessage, fatalWasmInitializationMessage, type StartupTarget } from "./startup-policy.ts";
import { WasmDocumentMemoryError, type DocumentHostTransitionOutcome, type WasmDocumentMemoryOwner, type WasmMemoryAdmissionTicket } from "./wasm-document-memory-owner.ts";
import { WasmHostInitializationError } from "./wasm-host-initialization-error.ts";
import type { StrictSaveEnvelope } from "../save/schema/root.ts";
import type { SessionSetup } from "../types/engine.ts";

export type HostTransitionOutcome = DocumentHostTransitionOutcome;
type SessionSelection = { setup: SessionSetup; seed: bigint; archive: StrictSaveEnvelope | null };

export interface SessionHostAdapter {
  hostTransitionRef: { current: Promise<HostTransitionOutcome> };
  checkEnvironment(): void;
  prepareArchive?(archive: StrictSaveEnvelope): Promise<void>;
  admit?(selection: SessionSelection): SessionSelection;
  createHost(selection: SessionSelection, onSpawnFailure: (failure: HostFailure) => void, onProgress: (message: string) => void): Promise<EngineHost>;
  loadArchive?(host: EngineHost, archive: StrictSaveEnvelope): Promise<void>;
  stopBeforeRelease(host: EngineHost): Promise<void> | undefined;
  beforeDispose(host: EngineHost): Promise<void> | undefined;
  finishRelease(): Promise<void> | undefined;
  describeStartupFailure(error: unknown): string | HostFailure;
}

interface HostAdapterOptions {
  target: StartupTarget;
  hostTransitionRef: SessionHostAdapter["hostTransitionRef"];
  checkWasmEnvironment(): void;
  memoryOwner?: WasmDocumentMemoryOwner;
  prepareWasmRestoreCapability?(archive: StrictSaveEnvelope): Promise<void>;
  createHost(setup: SessionSetup, seed: bigint, target: StartupTarget, onSpawnFailure: (failure: HostFailure) => void,
    archive: StrictSaveEnvelope | null, ticket?: WasmMemoryAdmissionTicket, onProgress?: (message: string) => void): Promise<EngineHost>;
}

export function createSessionHostAdapter(options: HostAdapterOptions): SessionHostAdapter {
  const { target } = options;
  const memoryOwner = target.kind === "wasm" ? options.memoryOwner : undefined;
  let ticket: WasmMemoryAdmissionTicket | undefined;
  return {
    hostTransitionRef: options.hostTransitionRef,
    checkEnvironment() {
      if (target.kind === "wasm") options.checkWasmEnvironment();
    },
    prepareArchive: target.kind === "wasm" ? options.prepareWasmRestoreCapability : undefined,
    admit: memoryOwner === undefined ? undefined : ({ setup, seed, archive }) => {
      const admitted = memoryOwner.admit(archive === null ? { kind: "new", setup, seed: seed.toString() } : { kind: "load", archive });
      ticket = admitted.ticket;
      const intent = admitted.intent;
      return intent.kind === "load"
        ? { setup: intent.archive.setup, seed: BigInt(intent.archive.seed), archive: intent.archive }
        : { setup: intent.setup, seed: BigInt(intent.seed), archive: null };
    },
    createHost({ setup, seed, archive }, onSpawnFailure, onProgress) {
      return options.createHost(setup, seed, target, onSpawnFailure, archive, ticket, onProgress);
    },
    loadArchive: target.kind === "wasm" ? undefined : (host, archive) => host.load(archive),
    stopBeforeRelease(host) {
      if (ticket === undefined && (target.kind !== "remote" || target.market === undefined)) return host.stop();
    },
    beforeDispose(host) {
      if (ticket !== undefined) return host.stop();
    },
    finishRelease() {
      if (memoryOwner !== undefined && ticket !== undefined) return memoryOwner.finish(ticket);
    },
    describeStartupFailure(error) {
      if (target.kind === "tauri") return fatalDesktopInitializationMessage(error);
      if (target.kind === "remote") return fatalRemoteInitializationMessage(error);
      if (error instanceof WasmHostInitializationError) return error.failure;
      if (error instanceof WasmDocumentMemoryError) return error;
      return fatalWasmInitializationMessage(error);
    },
  };
}
