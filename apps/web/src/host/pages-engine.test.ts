import { afterEach, expect, test, vi } from "vitest";
import { pagesEngine, preparePagesEngine } from "./pages-engine.ts";

afterEach(() => vi.unstubAllGlobals());

test("同一网页多次启动只请求一次 WASM 并共享编译结果", async () => {
  const request = vi.fn(async () => new Response(new Uint8Array([0,97,115,109,1,0,0,0]), {
    headers: { "Content-Type": "application/wasm" },
  }));
  vi.stubGlobal("fetch", request);
  preparePagesEngine();
  expect(request).toHaveBeenCalledTimes(1);
  const module = await pagesEngine();
  expect(module).toBeInstanceOf(WebAssembly.Module);
  expect(await pagesEngine()).toBe(module);
  expect(request).toHaveBeenCalledTimes(1);
});

test("下载错误在选择本地游戏时保留 HTTP 状态", async () => {
  vi.stubGlobal("fetch", async () => new Response(null, { status: 503 }));
  preparePagesEngine();
  await expect(pagesEngine()).rejects.toThrow("HTTP 503");
});
