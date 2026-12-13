import { parseSetup } from "../save/schema/market.ts";
import { parseSaveSlot } from "../save/save-schema.ts";
import { validateDayEndArchive } from "../save/day-end-candidate.ts";
import { parsePlanU64 } from "../utils/plan-identity.ts";
import { WASM_PRODUCT_MEMORY_CAPACITY, WASM_PRODUCT_MEMORY_CAPACITY_PAGES } from "./wasm-memory-capacity.ts";
import type { WasmEnforcedMemoryCapacity } from "./wasm-memory-capacity.ts";
import type { SessionSetup } from "../types/engine.ts";
import type { StrictSaveEnvelope } from "../save/schema/root.ts";
import type { WasmFinalRelease } from "../../../../packages/libos/browser/wasm-final-release.ts";
export type { WasmFinalRelease } from "../../../../packages/libos/browser/wasm-final-release.ts";

type SessionIntent =
  | { readonly kind: "new"; readonly setup: SessionSetup; readonly seed: string }
  | { readonly kind: "load"; readonly archive: StrictSaveEnvelope };

/** 工厂必须在首次 Worker/init 可能分配 Memory 之前同步登记一次，构造失败也须完成该回执。 */
export interface WasmMemoryAdmissionTicket {
  readonly intent: SessionIntent;
  readonly selection: WasmEnforcedMemoryCapacity;
  readonly restoreCapability: VerifiedWasmRestoreCapability | null;
  registerRelease(release: Promise<WasmFinalRelease>): void;
}
const admittedIntents = new WeakMap<WasmMemoryAdmissionTicket, SessionIntent>();

/** 仅在 registerRelease 成功后读取此票唯一已校验且冻结的载入档。 */
export function requireAdmittedLoadArchive(ticket: WasmMemoryAdmissionTicket, supplied: unknown): StrictSaveEnvelope {
  const intent = admittedIntents.get(ticket);
  if (intent === undefined) throw new Error("Memory admission ticket 不是 owner 签发的票");
  if (intent.kind !== "load" || intent.archive !== supplied) throw new Error("初始档与 admission ticket 的冻结意图不一致");
  return intent.archive;
}
/** 来源是实际发布包导出和 glue 解析；装载器仍须在分配前核对真实 WASM 字节身份。 */
export interface VerifiedWasmRestoreCapability {
  readonly kind: "verified-package";
  readonly wasmSha256: string;
  readonly glueSha256: string;
  readonly sourceSha256: string;
  readonly buildManifestSha256: string;
  readonly exports: readonly string[];
}
export interface WasmRestoreCapabilitySource {
  forArchive(archive: StrictSaveEnvelope): VerifiedWasmRestoreCapability | null;
}
export type DocumentHostTransitionOutcome = { readonly kind: "released" } | { readonly kind: "failed"; readonly error: unknown };
export interface WasmDocumentMemoryOwnerOptions {
  readCapacity(): WasmEnforcedMemoryCapacity | null;
  restoreCapabilities?: WasmRestoreCapabilitySource;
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
export type WasmMemoryAdmission = {
  kind: "admitted";
  ticket: WasmMemoryAdmissionTicket;
  intent: SessionIntent;
};

function integer(value: unknown, field: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) throw new WasmDocumentMemoryError("MEMORY_RELEASE_INVALID", `${field} 必须为非负 safe integer bytes`);
  return value;
}
function deepFreeze<Value>(value: Value): Value {
  if (value !== null && typeof value === "object") {
    for (const child of Object.values(value)) deepFreeze(child);
    Object.freeze(value);
  }
  return value;
}
function capacity(value: WasmEnforcedMemoryCapacity): WasmEnforcedMemoryCapacity {
  const copy = structuredClone(value);
  if (copy.kind !== "enforced-capacity" || integer(copy.initialPages, "initialPages") === 0
    || integer(copy.maximumPages, "maximumPages") < copy.initialPages || copy.maximumPages > WASM_PRODUCT_MEMORY_CAPACITY_PAGES
    || integer(copy.liveUpperBoundBytes, "liveUpperBoundBytes") !== copy.maximumPages * 65536) {
    throw new WasmDocumentMemoryError("MEMORY_CAPACITY_INVALID", "Memory 上界必须来自实际 maximum 整页构造，不能使用当前长度或观测峰值");
  }
  return deepFreeze(copy);
}
function restoreCapability(value: VerifiedWasmRestoreCapability): VerifiedWasmRestoreCapability {
  const copy = structuredClone(value);
  if (copy.kind !== "verified-package" || !Array.isArray(copy.exports)
    || !copy.exports.includes("restore_json") || !copy.exports.includes("facade_slot_init_for_restore_json")
    || !copy.exports.includes("restore_prepared") || !copy.exports.includes("clear_prepared_restore") || !copy.exports.includes("commit_session_replacement") || !copy.exports.includes("prepare_session_replacement") || !copy.exports.includes("fence_session_replacement")) {
    throw new WasmDocumentMemoryError("WASM_RESTORE_TOPOLOGY_NOT_READY", "真实发布包尚未证明 String restore 与 topology 导出，未消费存档或分配 Memory");
  }
  for (const field of ["wasmSha256", "glueSha256", "sourceSha256", "buildManifestSha256"] as const) {
    if (typeof copy[field] !== "string" || !/^[a-f0-9]{64}$/.test(copy[field])) throw new WasmDocumentMemoryError("WASM_RESTORE_TOPOLOGY_NOT_READY", `真实发布包缺少 ${field} 身份绑定`);
  }
  return deepFreeze(copy);
}
function freezeIntent(value: SessionIntent): SessionIntent {
  if (value.kind === "load") return { kind: "load", archive: validateDayEndArchive(parseSaveSlot(structuredClone(value.archive))) };
  if (value.kind !== "new") throw new Error("Memory 开局意图必须为 new 或 load");
  const setup = parseSetup(structuredClone(value.setup), "memory.intent.setup");
  if (setup.simulation_policy_id !== "a-share-simulation") throw new Error("Memory 新局必须使用 a-share-simulation");
  return { kind: "new", setup, seed: parsePlanU64(value.seed, "memory.intent.seed") };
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

  admit(value: SessionIntent): WasmMemoryAdmission {
    this.assertUsable();
    if (this.active !== undefined) throw new WasmDocumentMemoryError("MEMORY_PREVIOUS_RELEASE_PENDING", "上一实例的真实 Memory 释放尚未完成，禁止创建下一实例");
    const configured = this.options.readCapacity();
    if (configured === null) throw new WasmDocumentMemoryError("MEMORY_MEASUREMENT_NOT_READY", "尚未提供 WebAssembly.Memory 构造参数");
    const chosen = capacity(configured);
    const intent = deepFreeze(freezeIntent(value));
    let verifiedRestore: VerifiedWasmRestoreCapability | null = null;
    if (intent.kind === "load") {
      const verified = this.options.restoreCapabilities === undefined ? null : this.options.restoreCapabilities.forArchive(intent.archive);
      if (verified === null) throw new WasmDocumentMemoryError("WASM_RESTORE_TOPOLOGY_NOT_READY", "当前发布包尚无已验证的 String restore 能力，未消费日终存档或分配 Memory。", { operation: "restore" });
      verifiedRestore = restoreCapability(verified);
    }
    const bound = chosen.liveUpperBoundBytes;
    const state: TicketState = { ticket: { intent, selection: chosen, restoreCapability: verifiedRestore, registerRelease: (release) => {
      if (state.release !== undefined) throw new Error("每次 admission 只能登记一次 Memory release");
      if (this.active !== state) throw new Error("Memory admission ticket 已失效");
      state.release = Promise.resolve(release).then((result) => ({ kind: "fulfilled", value: result }), (error) => ({ kind: "rejected", error }));
    } }, bound };
    Object.freeze(state.ticket);
    this.active = state; this.tickets.set(state.ticket, state); admittedIntents.set(state.ticket, intent);
    return { kind: "admitted", ticket: state.ticket, intent };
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
const restoreSources = new WeakMap<object, WasmRestoreCapabilitySource>();
/** 发布包 producer 安装实际导出/身份能力源；该接口不把容量或 observed sample 当恢复支持。 */
export function configureDocumentWasmRestoreCapabilities(documentKey: object, source: WasmRestoreCapabilitySource): void {
  if (restoreSources.has(documentKey)) throw new Error("每 document 只能安装一次真实 WASM restore capability source");
  restoreSources.set(documentKey, source);
}
export function getDocumentWasmMemoryOwner(documentKey: object, create?: () => WasmDocumentMemoryOwner): WasmDocumentMemoryOwner {
  const existing = owners.get(documentKey);
  if (existing !== undefined) return existing;
  const owner = create === undefined ? new WasmDocumentMemoryOwner({
    readCapacity: () => WASM_PRODUCT_MEMORY_CAPACITY,
    restoreCapabilities: { forArchive: (archive) => {
      const source = restoreSources.get(documentKey); return source === undefined ? null : source.forArchive(archive);
    } },
  }) : create();
  owners.set(documentKey, owner); return owner;
}
