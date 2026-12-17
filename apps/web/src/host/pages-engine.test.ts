import { describe, expect, it } from "vitest";
import {
  loadPagesEngineModule,
  pagesEngine,
  preparePagesEngine,
  retryPagesEngine,
  subscribePagesEngineProgress,
  type PagesEngineProgress,
} from "./pages-engine.ts";

function fakeWasmModule(): WebAssembly.Module {
  return {} as WebAssembly.Module;
}

describe("pages-engine WASM 预热加载与断流超时", () => {
  it("按块读取响应体时实时广播 downloading -> compiling -> ready 进度", async () => {
    const chunkA = new Uint8Array(300 * 1024);
    const chunkB = new Uint8Array(300 * 1024);
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(chunkA);
        controller.enqueue(chunkB);
        controller.close();
      },
    });
    const observed: PagesEngineProgress[] = [];
    const unsubscribe = subscribePagesEngineProgress((p) => observed.push(p));
    try {
      const mod = await loadPagesEngineModule({
        url: "https://example.test/web_wasm_bg.wasm",
        fetchFn: async () =>
          new Response(stream, {
            status: 200,
            headers: {
              "content-type": "application/wasm",
              "content-length": String(chunkA.byteLength + chunkB.byteLength),
            },
          }),
        compileFn: async (bytes) => {
          expect((bytes as Uint8Array).byteLength).toBe(chunkA.byteLength + chunkB.byteLength);
          return fakeWasmModule();
        },
        headerTimeoutMs: 2_000,
        stallTimeoutMs: 2_000,
      });
      expect(mod).toBeDefined();
      expect(observed.some((p) => p.phase === "downloading" && p.receivedBytes > 0)).toBe(true);
      expect(observed.some((p) => p.phase === "compiling")).toBe(true);
      expect(observed[observed.length - 1]?.phase).toBe("ready");
    } finally {
      unsubscribe();
    }
  });

  it("响应体中途停滞超过 stallTimeoutMs 时自动中止并抛出明确错误，而非永久挂死", async () => {
    const stalledStream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array(1024));
        // 故意不 close 也不再推字节，模拟 CDN/反代中途断流卡死
      },
    });
    await expect(
      loadPagesEngineModule({
        url: "https://example.test/stalled.wasm",
        fetchFn: async () =>
          new Response(stalledStream, {
            status: 200,
            headers: { "content-type": "application/wasm" },
          }),
        compileFn: async () => fakeWasmModule(),
        headerTimeoutMs: 1_000,
        stallTimeoutMs: 60,
      }),
    ).rejects.toThrow(/下载停滞/);
  });

  it("预热失败后调用 retryPagesEngine 可清除坏缓存并成功恢复", async () => {
    preparePagesEngine({
      url: "https://example.test/fail.wasm",
      fetchFn: async () => new Response(null, { status: 503 }),
      compileFn: async () => fakeWasmModule(),
      headerTimeoutMs: 1_000,
      stallTimeoutMs: 1_000,
    });
    await expect(pagesEngine()).rejects.toThrow(/HTTP 503/);

    const okModule = fakeWasmModule();
    retryPagesEngine({
      url: "https://example.test/ok.wasm",
      fetchFn: async () =>
        new Response(new Uint8Array([0, 97, 115, 109]), {
          status: 200,
          headers: { "content-type": "application/wasm" },
        }),
      compileFn: async () => okModule,
      headerTimeoutMs: 1_000,
      stallTimeoutMs: 1_000,
    });
    await expect(pagesEngine()).resolves.toBe(okModule);
  });

  it("重试发起新代际后，旧代际延迟失败不得覆盖新代际的 ready 状态与句柄（对应 TLA+ PagesEngineLoader）", async () => {
    let rejectOldFetch!: (err: Error) => void;
    const oldFetchPromise = new Promise<Response>((_resolve, reject) => {
      rejectOldFetch = reject;
    });

    preparePagesEngine({
      url: "https://example.test/old-slow.wasm",
      fetchFn: () => oldFetchPromise,
      compileFn: async () => fakeWasmModule(),
      headerTimeoutMs: 5_000,
      stallTimeoutMs: 5_000,
    });

    const newModule = fakeWasmModule();
    retryPagesEngine({
      url: "https://example.test/new-fast.wasm",
      fetchFn: async () =>
        new Response(new Uint8Array([0, 97, 115, 109]), {
          status: 200,
          headers: { "content-type": "application/wasm" },
        }),
      compileFn: async () => newModule,
      headerTimeoutMs: 1_000,
      stallTimeoutMs: 1_000,
    });

    await expect(pagesEngine()).resolves.toBe(newModule);

    // 模拟被取代的旧代际此时才超时/失败，绝不能污染最新代际的状态
    const observed: PagesEngineProgress[] = [];
    const unsubscribe = subscribePagesEngineProgress((p) => observed.push(p));
    try {
      rejectOldFetch(new Error("old attempt timed out"));
      await new Promise((r) => setTimeout(r, 20));
      expect(observed[observed.length - 1]?.phase).toBe("ready");
      await expect(pagesEngine()).resolves.toBe(newModule);
    } finally {
      unsubscribe();
    }
  });
});
