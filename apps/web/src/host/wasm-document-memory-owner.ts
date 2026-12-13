import { WASM_PRODUCT_MEMORY_CAPACITY, WASM_PRODUCT_MEMORY_CAPACITY_PAGES } from "./wasm-memory-capacity.ts";
import type { WasmEnforcedMemoryCapacity } from "./wasm-memory-capacity.ts";
import type { WasmFinalRelease } from "../../../../packages/libos/browser/wasm-final-release.ts";
export type { WasmFinalRelease } from "../../../../packages/libos/browser/wasm-final-release.ts";

/** 工厂必须在首次 Worker/init 可能分配 Memory 之前同步登记一次，构造失败也须完成该回执。 */
export interface WasmMemoryAdmissionTicket {
  registerRelease(release: Promise<WasmFinalRelease>): void;
}
export type DocumentHostTransitionOutcome = { readonly kind: "released" } | { readonly kind: "failed"; readonly error: unknown };
export interface WasmDocumentMemoryOwnerOptions {
  readCapacity(): WasmEnforcedMemoryCapacity | null;
}
export class WasmDocumentMemoryError extends Error {
  readonly where = "wasm-document-memory-owner";
  readonly recoverable: boolean;
  readonly recoveryActions: readonly string[];
  readonly code: string;
  readonly context: Readonly<Record<string, unknown>>;
  constructor(code: string, message: string, context: Readonly<Record<string, unknown>> = {}, cause?: unknown) {
    super(message, { cause }); this.code = code; this.context = context;
    this.recoverable = code === "MEMORY_MEASUREMENT_NOT_READY";
    this.recoveryActions = this.recoverable ? ["确认日终存档或新局选择", "保留错误详情反馈"] : ["保留错误详情反馈", "关闭标签页后重新打开"];
  }
}

type ReleaseOutcome = { kind: "fulfilled"; value: WasmFinalRelease } | { kind: "rejected"; error: unknown };
type TicketState = {
  ticket: WasmMemoryAdmissionTicket;
  bound: number;
  release?: Promise<ReleaseOutcome>;
  finishing?: Promise<void>;
};
function integer(value: unknown, field: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) throw new WasmDocumentMemoryError("MEMORY_RELEASE_INVALID", `${field} 必须为非负 safe integer bytes`);
  return value;
}
function capacity(value: WasmEnforcedMemoryCapacity): WasmEnforcedMemoryCapacity {
  const copy = structuredClone(value);
  if (copy.kind !== "enforced-capacity" || integer(copy.initialPages, "initialPages") === 0
    || integer(copy.maximumPages, "maximumPages") < copy.initialPages || copy.maximumPages > WASM_PRODUCT_MEMORY_CAPACITY_PAGES
    || integer(copy.liveUpperBoundBytes, "liveUpperBoundBytes") !== copy.maximumPages * 65536) {
    throw new WasmDocumentMemoryError("MEMORY_CAPACITY_INVALID", "Memory 上界必须来自实际 maximum 整页构造，不能使用当前长度或观测峰值");
  }
  return Object.freeze(copy);
}
/** 每个 document 同时只允许一个尚未完成释放的实例。 */
export class WasmDocumentMemoryOwner {
  readonly hostTransitionRef: { current: Promise<DocumentHostTransitionOutcome> } = { current: Promise.resolve({ kind: "released" }) };
  private terminal?: { error: unknown };
  private active?: TicketState;
  private readonly tickets = new WeakMap<WasmMemoryAdmissionTicket, TicketState>();

  private readonly options: WasmDocumentMemoryOwnerOptions;
  constructor(options: WasmDocumentMemoryOwnerOptions) { this.options = options; }
  private assertUsable(): void { if (this.terminal !== undefined) throw this.terminal.error; }
  private fail(error: unknown): never { if (this.terminal === undefined) this.terminal = { error }; throw this.terminal.error; }

  admit(): WasmMemoryAdmissionTicket {
    this.assertUsable();
    if (this.active !== undefined) throw new WasmDocumentMemoryError("MEMORY_PREVIOUS_RELEASE_PENDING", "上一实例的真实 Memory 释放尚未完成，禁止创建下一实例");
    const configured = this.options.readCapacity();
    if (configured === null) throw new WasmDocumentMemoryError("MEMORY_MEASUREMENT_NOT_READY", "尚未提供 WebAssembly.Memory 构造参数");
    const chosen = capacity(configured);
    const bound = chosen.liveUpperBoundBytes;
    const state: TicketState = { ticket: { registerRelease: (release) => {
      if (state.release !== undefined) throw new Error("每次 admission 只能登记一次 Memory release");
      if (this.active !== state) throw new Error("Memory admission ticket 已失效");
      state.release = Promise.resolve(release).then((result) => ({ kind: "fulfilled", value: result }), (error) => ({ kind: "rejected", error }));
    } }, bound };
    Object.freeze(state.ticket);
    this.active = state; this.tickets.set(state.ticket, state);
    return state.ticket;
  }
  finish(ticket: WasmMemoryAdmissionTicket): Promise<void> {
    const state = this.tickets.get(ticket);
    if (state === undefined) return Promise.reject(new Error("不属于本 document owner 的 Memory ticket"));
    if (state.finishing !== undefined) return state.finishing;
    state.finishing = this.finishOnce(state);
    return state.finishing;
  }
  private async finishOnce(state: TicketState): Promise<void> {
    try {
      if (state.release === undefined) throw new WasmDocumentMemoryError("MEMORY_RELEASE_UNREGISTERED", "宿主工厂没有在可能分配前登记真实 Memory 终结回执，无法确认上一局已释放。");
      const outcome = await state.release;
      if (outcome.kind === "rejected") throw outcome.error;
      const result = outcome.value;
      let finalBytes: number;
      if (result.kind === "not-allocated") finalBytes = 0;
      else {
        if (result.kind !== "released" || result.growthStopped !== true || result.referencesDropped !== true) throw new WasmDocumentMemoryError("MEMORY_RELEASE_INVALID", "Memory 终结回执未证明停止增长与清除强引用");
        finalBytes = integer(result.finalBytes, "finalBytes");
      }
      if (finalBytes > state.bound) throw new WasmDocumentMemoryError("MEMORY_CAPACITY_BOUND_EXCEEDED", "实际 Memory 终值超过本次强制构造上界。", { finalBytes, liveUpperBoundBytes: state.bound });
      this.active = undefined;
    } catch (error) { this.fail(error); }
  }
}

const owners = new WeakMap<object, WasmDocumentMemoryOwner>();
export function getDocumentWasmMemoryOwner(documentKey: object, create?: () => WasmDocumentMemoryOwner): WasmDocumentMemoryOwner {
  const existing = owners.get(documentKey);
  if (existing !== undefined) return existing;
  const owner = create === undefined ? new WasmDocumentMemoryOwner({
    readCapacity: () => WASM_PRODUCT_MEMORY_CAPACITY,
  }) : create();
  owners.set(documentKey, owner); return owner;
}
