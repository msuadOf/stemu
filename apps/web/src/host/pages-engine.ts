// Pages 在启动选择页就开始下载和编译。只共享 Module，每局仍由 Worker 创建自己的 Memory。
export type PagesEnginePhase = "idle" | "downloading" | "compiling" | "ready" | "error";

export interface PagesEngineProgress {
  readonly phase: PagesEnginePhase;
  readonly receivedBytes: number;
  readonly totalBytes: number | null;
  readonly message: string;
}

export interface LoadPagesEngineOptions {
  readonly url?: URL | string;
  readonly fetchFn?: typeof fetch;
  readonly compileFn?: (bytes: BufferSource) => Promise<WebAssembly.Module>;
  readonly headerTimeoutMs?: number;
  readonly stallTimeoutMs?: number;
}

const DEFAULT_HEADER_TIMEOUT_MS = 20_000;
const DEFAULT_STALL_TIMEOUT_MS = 15_000;
const PROGRESS_EMIT_STEP_BYTES = 256 * 1024;

type PreparationResult = { module: WebAssembly.Module } | { error: unknown };

interface ResumeCache {
  url: string;
  chunks: Uint8Array[];
  receivedBytes: number;
  totalBytes: number | null;
  etag: string | null;
  lastModified: string | null;
}

let preparation: Promise<PreparationResult> | undefined;
let preparationFailed = false;
/** 单调递增的预热尝试代际号，与 TLA+ 规约 PagesEngineLoader.activeGen 对应，防止旧代际回调覆盖新代际状态。 */
let activeGeneration = 0;
let activeController: AbortController | null = null;
/** 中断后保留已下载字节，重试时发送 HTTP Range 请求实现断点续传。 */
let resumeCache: ResumeCache | null = null;

/** 仅用于测试清理跨用例残留的断点续传缓存。 */
export function clearPagesEngineResumeCache(): void {
  resumeCache = null;
}

function parseContentRange(header: string | null): { start: number; total: number | null } | null {
  if (header === null) return null;
  const match = /^bytes\s+(\d+)-(\d+)\/(\d+|\*)$/i.exec(header.trim());
  if (match === null) return null;
  const start = Number.parseInt(match[1]!, 10);
  const totalRaw = match[3]!;
  const total = totalRaw === "*" ? null : Number.parseInt(totalRaw, 10);
  if (!Number.isFinite(start) || start < 0) return null;
  if (total !== null && (!Number.isFinite(total) || total <= 0)) return null;
  return { start, total };
}
let currentProgress: PagesEngineProgress = {
  phase: "idle",
  receivedBytes: 0,
  totalBytes: null,
  message: "正在从后端加载初始化设置选项…",
};
const listeners = new Set<(progress: PagesEngineProgress) => void>();

function formatMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function setProgressForGeneration(generation: number, next: PagesEngineProgress): void {
  if (generation !== activeGeneration) return;
  currentProgress = next;
  for (const listener of listeners) {
    listener(next);
  }
}

export function getPagesEngineProgress(): PagesEngineProgress {
  return currentProgress;
}

export function subscribePagesEngineProgress(
  listener: (progress: PagesEngineProgress) => void,
): () => void {
  listeners.add(listener);
  listener(currentProgress);
  return () => {
    listeners.delete(listener);
  };
}

function withTimeout<T>(promise: Promise<T>, timeoutMs: number, onTimeout: () => Error): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(onTimeout());
    }, timeoutMs);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (err: unknown) => {
        clearTimeout(timer);
        reject(err);
      },
    );
  });
}

function concatChunks(chunks: readonly Uint8Array[], totalBytes: number): Uint8Array<ArrayBuffer> {
  const merged = new Uint8Array(new ArrayBuffer(totalBytes));
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return merged;
}

export async function loadPagesEngineModule(
  options: LoadPagesEngineOptions = {},
): Promise<WebAssembly.Module> {
  const generation = ++activeGeneration;
  return loadPagesEngineModuleForGeneration(generation, options);
}

async function loadPagesEngineModuleForGeneration(
  generation: number,
  options: LoadPagesEngineOptions = {},
): Promise<WebAssembly.Module> {
  const url = options.url ?? new URL("../../wasm-pkg/web_wasm_bg.wasm", import.meta.url);
  const urlKey = String(url);
  const fetchFn = options.fetchFn ?? globalThis.fetch.bind(globalThis);
  const compileFn = options.compileFn ?? ((bytes: BufferSource) => WebAssembly.compile(bytes));
  const headerTimeoutMs = options.headerTimeoutMs ?? DEFAULT_HEADER_TIMEOUT_MS;
  const stallTimeoutMs = options.stallTimeoutMs ?? DEFAULT_STALL_TIMEOUT_MS;

  const start = performance.now();
  const log = (message: string) =>
    console.info("[游戏启动] WASM", Math.round(performance.now() - start), "ms", message);

  const fetchWithOptionalRange = async (allowResume: boolean): Promise<{
    response: Response;
    controller: AbortController;
    resumeFrom: ResumeCache | null;
  }> => {
    const resumeFrom =
      allowResume && resumeCache !== null && resumeCache.url === urlKey && resumeCache.receivedBytes > 0
        ? resumeCache
        : null;
    const headers: Record<string, string> = {};
    if (resumeFrom !== null) {
      headers.Range = `bytes=${resumeFrom.receivedBytes}-`;
      if (resumeFrom.etag !== null) {
        headers["If-Range"] = resumeFrom.etag;
      } else if (resumeFrom.lastModified !== null) {
        headers["If-Range"] = resumeFrom.lastModified;
      }
      log(`断点续传（从 ${formatMb(resumeFrom.receivedBytes)} 起）`);
      setProgressForGeneration(generation, {
        phase: "downloading",
        receivedBytes: resumeFrom.receivedBytes,
        totalBytes: resumeFrom.totalBytes,
        message: `正在断点续传本地行情引擎（已缓存 ${formatMb(resumeFrom.receivedBytes)}）…`,
      });
    } else {
      log("开始下载");
      setProgressForGeneration(generation, {
        phase: "downloading",
        receivedBytes: 0,
        totalBytes: null,
        message: "正在连接并下载本地行情引擎…",
      });
    }
    const controller = new AbortController();
    activeController = controller;
    const init: RequestInit =
      Object.keys(headers).length > 0
        ? { signal: controller.signal, headers }
        : { signal: controller.signal };
    const response = await withTimeout(
      fetchFn(url, init),
      headerTimeoutMs,
      () => {
        controller.abort();
        return new Error(`连接行情引擎超时（超过 ${Math.round(headerTimeoutMs / 1000)} 秒未收到响应），请检查网络后重试`);
      },
    );
    return { response, controller, resumeFrom };
  };

  let response: Response;
  let controller: AbortController;
  let resumeFrom: ResumeCache | null;
  try {
    ({ response, controller, resumeFrom } = await fetchWithOptionalRange(true));
    if (response.status === 416 && resumeFrom !== null) {
      resumeCache = null;
      ({ response, controller, resumeFrom } = await fetchWithOptionalRange(false));
    }
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    const cachedBytes = resumeCache?.url === urlKey ? resumeCache.receivedBytes : 0;
    const cachedTotal = resumeCache?.url === urlKey ? resumeCache.totalBytes : null;
    setProgressForGeneration(generation, { phase: "error", receivedBytes: cachedBytes, totalBytes: cachedTotal, message });
    throw err;
  }

  const contentType = response.headers.get("content-type");
  const contentLengthRaw = response.headers.get("content-length");
  const contentEncoding = response.headers.get("content-encoding");
  const etag = response.headers.get("etag");
  const lastModified = response.headers.get("last-modified");
  const parsedRange = response.status === 206 ? parseContentRange(response.headers.get("content-range")) : null;

  log(`HTTP ${response.status}，${contentType}`);
  if (!response.ok) {
    const err = new Error(`WASM 请求失败，HTTP ${response.status}`);
    const cachedBytes = resumeCache?.url === urlKey ? resumeCache.receivedBytes : 0;
    const cachedTotal = resumeCache?.url === urlKey ? resumeCache.totalBytes : null;
    setProgressForGeneration(generation, { phase: "error", receivedBytes: cachedBytes, totalBytes: cachedTotal, message: err.message });
    throw err;
  }

  // 仅当服务器明确返回 206 Partial Content、未启用内容压缩且起始字节严格对齐时沿用前缀缓存；
  // 若服务器返回 200 OK（不支持 Range 或 ETag 已更新），则自动从 0 重新接收，绝不拼接错位字节。
  const resumedCache: ResumeCache | null =
    response.status === 206 &&
    resumeFrom !== null &&
    contentEncoding === null &&
    parsedRange !== null &&
    parsedRange.start === resumeFrom.receivedBytes
      ? resumeFrom
      : null;

  if (resumedCache === null && resumeFrom !== null && response.status === 206) {
    resumeCache = null;
    const err = new Error("断点续传字节偏移不匹配，已重置缓存，请重试");
    setProgressForGeneration(generation, { phase: "error", receivedBytes: 0, totalBytes: null, message: err.message });
    throw err;
  }

  // 若响应带 gzip/br 压缩，浏览器 reader 读取的是解压后字节数，不与压缩后的 content-length 混算百分比。
  const parsedLength =
    contentLengthRaw !== null && contentEncoding === null ? Number.parseInt(contentLengthRaw, 10) : Number.NaN;
  const totalBytes = resumedCache !== null
    ? (parsedRange?.total ?? (Number.isFinite(parsedLength) && parsedLength > 0 ? resumedCache.receivedBytes + parsedLength : resumedCache.totalBytes))
    : (Number.isFinite(parsedLength) && parsedLength > 0 ? parsedLength : null);

  let bytes: Uint8Array<ArrayBuffer>;
  if (response.body !== null && typeof response.body.getReader === "function") {
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = resumedCache !== null ? [...resumedCache.chunks] : [];
    let receivedBytes = resumedCache !== null ? resumedCache.receivedBytes : 0;
    let lastReportedBytes = receivedBytes;
    const canCacheForResume = contentEncoding === null;
    if (canCacheForResume) {
      resumeCache = { url: urlKey, chunks, receivedBytes, totalBytes, etag, lastModified };
    } else {
      resumeCache = null;
    }
    try {
      for (;;) {
        const result = await withTimeout(reader.read(), stallTimeoutMs, () => {
          controller.abort();
          void reader.cancel().catch(() => {});
          return new Error(
            `本地行情引擎下载停滞超过 ${Math.round(stallTimeoutMs / 1000)} 秒（已接收 ${formatMb(receivedBytes)}），请点击续传重试`,
          );
        });
        if (result.done) break;
        const chunk = result.value;
        chunks.push(chunk);
        receivedBytes += chunk.byteLength;
        if (canCacheForResume) {
          resumeCache = { url: urlKey, chunks, receivedBytes, totalBytes, etag, lastModified };
        }
        if (
          receivedBytes === chunk.byteLength ||
          receivedBytes - lastReportedBytes >= PROGRESS_EMIT_STEP_BYTES
        ) {
          lastReportedBytes = receivedBytes;
          const pctText =
            totalBytes !== null && receivedBytes <= totalBytes
              ? ` / ${formatMb(totalBytes)} · ${Math.min(100, Math.round((receivedBytes * 100) / totalBytes))}%`
              : "";
          setProgressForGeneration(generation, {
            phase: "downloading",
            receivedBytes,
            totalBytes,
            message: `${resumedCache !== null ? "正在断点续传" : "正在下载"}本地行情引擎（已接收 ${formatMb(receivedBytes)}${pctText}）…`,
          });
        }
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setProgressForGeneration(generation, { phase: "error", receivedBytes, totalBytes, message });
      throw err;
    }
    bytes = concatChunks(chunks, receivedBytes);
  } else {
    const buf = await withTimeout(response.arrayBuffer(), stallTimeoutMs, () => {
      controller.abort();
      return new Error(`本地行情引擎下载超时（超过 ${Math.round(stallTimeoutMs / 1000)} 秒），请重试`);
    });
    const fresh = new Uint8Array(buf);
    bytes = resumedCache !== null ? concatChunks([...resumedCache.chunks, fresh], resumedCache.receivedBytes + fresh.byteLength) : fresh;
  }

  log(`下载完成（${formatMb(bytes.byteLength)}），开始编译`);
  setProgressForGeneration(generation, {
    phase: "compiling",
    receivedBytes: bytes.byteLength,
    totalBytes: bytes.byteLength,
    message: `行情引擎下载完成（${formatMb(bytes.byteLength)}），正在编译 WebAssembly…`,
  });

  const module = await compileFn(bytes);
  resumeCache = null;
  log("下载和编译完成");
  setProgressForGeneration(generation, {
    phase: "ready",
    receivedBytes: bytes.byteLength,
    totalBytes: bytes.byteLength,
    message: "正在从后端加载初始化设置选项…",
  });
  return module;
}

export function preparePagesEngine(options?: LoadPagesEngineOptions): void {
  activeController?.abort();
  const generation = ++activeGeneration;
  preparationFailed = false;
  preparation = loadPagesEngineModuleForGeneration(generation, options).then(
    (module) => ({ module }),
    (error: unknown) => {
      if (generation === activeGeneration) {
        preparationFailed = true;
      }
      console.error("[游戏启动] WASM 加载失败", error);
      return { error };
    },
  );
}

/** 清除失败或卡住的预热句柄并重新下载本地行情引擎。 */
export function retryPagesEngine(options?: LoadPagesEngineOptions): void {
  preparation = undefined;
  preparationFailed = false;
  preparePagesEngine(options);
}

export function pagesEngine(): Promise<WebAssembly.Module> | undefined {
  if (preparationFailed) {
    preparePagesEngine();
  }
  return preparation?.then((result) => {
    if ("error" in result) throw result.error;
    return result.module;
  });
}
