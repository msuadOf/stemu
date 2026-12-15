import type { HistoryPages } from "../save/quick-start.ts";
// 持久化副实例：不消费观察流，序列化和存储都在此执行。
import { readControlWord, readWaitAsync, sharedControlWord } from "../../../../packages/libos/browser/shared-substrate-publisher.ts";
import { bindFacadeThreadEnvironment, getArenaView, installFacadeSlotLayout } from "./engine-clock-env.ts";
import { instantiateFacadeModule, type FacadeSyncInitializer } from "./facade-wasm-module.ts";
import { parseFacadePrimarySubstrate } from "./facade-engine-protocol.ts";
import { parseSetup } from "../save/schema/market.ts";
import { WorkerCheckpointRepository } from "../save/worker-checkpoint-repository.ts";

type Bindings = FacadeSyncInitializer & {
  market_archive_take(chunks: Uint8Array<ArrayBuffer>[], receipts: Uint8Array<ArrayBuffer>[]): unknown;
  market_archive_write_result(sequence: bigint, failure?: string): void;
  market_archive_signal(): number;
  market_archive_bind_tombstone(address: number): void;
  market_archive_release(): void;
};

const scope = self as unknown as {
  postMessage(value: unknown): void;
  addEventListener(type: "message", listener: (event: MessageEvent<unknown>) => void): void;
  close(): void;
  readonly location: Location;
  readonly indexedDB: IDBFactory;
};

function record(value: unknown): Readonly<Record<string, unknown>> {
  if (value == null || typeof value !== "object" || Array.isArray(value)) throw new Error("归档消息必须为对象");
  return value as Readonly<Record<string, unknown>>;
}

function seq(value: unknown): bigint {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]*)$/.test(value) || BigInt(value) > 0xffffffffffffffffn) throw new Error("归档序号无效");
  return BigInt(value);
}

// 仅 E2E 构建开放写入闸门；正式构建不创建 BroadcastChannel，也不改变归档顺序。
function createE2EWriteGate() {
  const channel = new BroadcastChannel("stock-game-save-write-test");
  let armed = false;
  let release: ((fail: boolean) => void) | null = null;
  channel.onmessage = (event: MessageEvent<unknown>) => {
    const data = event.data;
    if (data === null || typeof data !== "object" || !("type" in data)) return;
    if (data.type === "arm") { armed = true; return; }
    if (data.type !== "release") return;
    const done = release;
    release = null;
    if (done === null) throw new Error("没有正在等待的归档写入");
    done("fail" in data && data.fail === true);
  };
  return {
    async afterCompression() {
      if (!armed) return;
      armed = false;
      channel.postMessage({ type: "entered", stage: "compressed" });
      const fail = await new Promise<boolean>(resolve => { release = resolve; });
      if (fail) throw new Error("验收压缩写入失败");
    },
  };
}

const e2eWriteGate = import.meta.env.MODE === "e2e" ? createE2EWriteGate() : null;

// 编码块仅归此 Worker 所有。压缩每取走一块就释放引用，避免整档滞留到写盘结束。
function* consumeChunks(chunks: Uint8Array<ArrayBuffer>[]) {
  chunks.reverse();
  while (chunks.length) yield chunks.pop()!;
}

let booted = false;
let clean = false;
async function bootstrap(raw: unknown): Promise<void> {
  if (booted) throw new Error("后台归档副实例只能装配一次");
  booted = true;
  const message = record(raw);
  if (message.type !== "bindCheckpoint" || typeof message.lease !== "string" || !/^[0-9a-f-]{36}$/.test(message.lease)
    || typeof message.address !== "number") throw new Error("后台归档启动身份无效");
  const generation = seq(message.generation);
  const writerEpoch = seq(message.writerEpoch);
  const substrate = parseFacadePrimarySubstrate({ type: "facadePrimarySubstrate", module: message.module, memory: message.memory, layout: message.layout, diagnostics: message.diagnostics });
  bindFacadeThreadEnvironment({ memory: substrate.memory, role: "ingress", postControl() { throw new Error("归档 Worker 不得创建计算线程"); } });
  let bindings: Bindings;
  if (substrate.diagnostics) {
    if (!import.meta.env.DEV) throw new Error("正式构建禁止 diagnostics WASM");
    const url = new URL("/wasm-diagnostics-pkg/web_wasm.js", scope.location.origin);
    bindings = await import(/* @vite-ignore */ url.href) as Bindings;
  } else bindings = await import("../../wasm-pkg/web_wasm.js") as unknown as Bindings;
  const exports = instantiateFacadeModule(bindings, substrate.module, substrate.memory);
  // 与池执行器相同，先运行 Rust TLS 析构，再释放实例栈并确认退场。
  if (!("libos_pal_teardown" in exports) || typeof exports.libos_pal_teardown !== "function") {
    throw new Error("归档 Worker 缺少 TLS 析构入口");
  }
  let repo: WorkerCheckpointRepository | undefined;
  try {
    bindings.market_archive_bind_tombstone(message.address);
    installFacadeSlotLayout(substrate.layout);
    getArenaView();
    const signal = sharedControlWord(substrate.memory, bindings.market_archive_signal());
    repo = new WorkerCheckpointRepository(scope.indexedDB, message.lease, e2eWriteGate?.afterCompression, message.receiptPages as HistoryPages | undefined);
    await repo.activate();

    const waitAsync = readWaitAsync();
    scope.postMessage({ type: "ready" });
    while (true) {
      const before = readControlWord(signal);
      const chunks: Uint8Array<ArrayBuffer>[] = [];
      const receipts: Uint8Array<ArrayBuffer>[] = [];
      const data = bindings.market_archive_take(chunks, receipts);
      if (data === null) {
        const waiting = waitAsync(signal, 0, before);
        if (waiting.async) await waiting.value;
        continue;
      }
      const packet = record(data);
      if (packet.kind === "closed") break;
      if (packet.kind === "skipped" && typeof packet.message === "string") {
        scope.postMessage({ type: "writeFailed", seq: seq(packet.seq).toString(), message: packet.message });
        continue;
      }
      if (packet.kind !== "checkpoint" || seq(packet.generation) !== generation || seq(packet.writerEpoch) !== writerEpoch) {
        throw new Error("归档任务收到不匹配的世代或租约");
      }
      const sequence = seq(packet.seq);
      const jsonBytes = Number(packet.jsonBytes);
      const memoryBytes = substrate.memory.buffer.byteLength;
      let applied: boolean;
      try {
        if (chunks.length === 0) throw new Error("归档任务缺少日终 gzip 正文");
        const compressed = new Blob(chunks);
        chunks.length = 0;
        scope.postMessage({ type: "encodingComplete", seq: packet.seq, jsonBytes, memoryBytes });
        console.info("[日终归档] 编码完成", { seq: packet.seq, jsonBytes, gzipBytes: compressed.size, memoryBytes });
        if (typeof packet.setupJson !== "string" || typeof packet.seed !== "string") throw new Error("归档任务缺少开局参数");
        const setup = parseSetup(JSON.parse(packet.setupJson), "setup");
        applied = await repo.writeJson(sequence, compressed, { setup, seed: packet.seed },
          receipts.length ? consumeChunks(receipts) : undefined);
        if (!applied) throw new Error("快速槽写入租约已被替换");
      } catch (error) {
        // 先在共享 Rust 写序列中阻断，再异步通知；后续候选不得越过漏档。
        console.error("[日终归档] 写入失败", { seq: packet.seq, jsonBytes, memoryBytes }, error);
        const cause = error instanceof Error ? error.cause : undefined;
        const message = [error instanceof Error ? error.stack ?? error.message : String(error),
          cause instanceof Error ? cause.stack ?? cause.message : cause,
          `jsonBytes=${jsonBytes} memoryBytes=${memoryBytes}`].filter(Boolean).join("\n");
        bindings.market_archive_write_result(sequence, message);
        scope.postMessage({ type: "writeFailed", seq: sequence.toString(), message, stack: error instanceof Error ? error.stack : undefined });
        continue;
      }
      bindings.market_archive_write_result(sequence);
      scope.postMessage({ type: "stored", seq: sequence.toString() });
    }
  } catch (error) {
    // WASM 已终止时，清理入口也可能抛错。先保留最早的异常及原始调用栈。
    console.error("[日终归档] Worker 异常", { memoryBytes: substrate.memory.buffer.byteLength }, error);
    throw error;
  } finally {
    try { await repo?.close(); }
    finally {
      bindings.market_archive_release();
      exports.libos_pal_teardown();
      exports.__wbindgen_thread_destroy(0, 0, 0);
      clean = true;
    }
  }
  scope.postMessage({ type: "closed" });
  scope.close();
}

scope.addEventListener("message", (event: MessageEvent<unknown>) => {
  void bootstrap(event.data).catch((error: unknown) => {
    scope.postMessage({ type: "failed", clean, message: error instanceof Error ? error.stack ?? error.message : String(error) });
    scope.close();
  });
});
