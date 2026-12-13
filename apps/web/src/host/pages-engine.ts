// Pages 在启动选择页就开始下载和编译。只共享 Module，每局仍由 Worker 创建自己的 Memory。
let preparation: Promise<{ module: WebAssembly.Module } | { error: unknown }> | undefined;

async function loadEngine() {
  const start = performance.now();
  const log = (message: string) => console.info("[游戏启动] WASM", Math.round(performance.now() - start), "ms", message);
  log("开始下载");
  const response = await fetch(new URL("../../wasm-pkg/web_wasm_bg.wasm", import.meta.url));
  log(`HTTP ${response.status}，${response.headers.get("content-type")}`);
  if (!response.ok) throw new Error(`WASM 请求失败，HTTP ${response.status}`);
  const module = await WebAssembly.compileStreaming(response);
  log("下载和流式编译完成");
  return module;
}

export function preparePagesEngine(): void {
  preparation = loadEngine().then(
    module => ({ module }),
    (error: unknown) => {
      console.error("[游戏启动] WASM 加载失败", error);
      return { error };
    },
  );
}

export function pagesEngine(): Promise<WebAssembly.Module> | undefined {
  return preparation?.then(result => {
    if ("error" in result) throw result.error;
    return result.module;
  });
}
