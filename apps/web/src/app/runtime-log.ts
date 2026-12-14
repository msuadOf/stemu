import { DEFAULT_SETUP } from "../config/defaults.ts";
import { tradingSecond } from "./quick-trading.ts";
import { errorLocation } from "./error-details.ts";

const historyKey = "stock-game.runtime-log";
const verboseKey = "stock-game.verbose";
type Progress = { day: number; tick: number; seq: number };

export function createRuntimeLog(page: Window) {
  let previous = "";
  let verbose = false;
  let storageError = "";
  const lines: string[] = [];
  let nextSample = 0;
  let nextWrite = 0;
  let latestError = "";
  let latest: Progress | undefined;
  let timing = DEFAULT_SETUP;
  const text = () => [latestError, ...lines].filter(Boolean).join("\n");
  const describe = ({ day, tick, seq }: Progress) => `第 ${day + 1} 个交易日 · 日内 ${Math.floor(tradingSecond(tick % timing.ticks_per_day, timing))} 秒 · seq ${seq}`;
  function storageFailed(error: unknown) {
    storageError = "运行日志无法保存到浏览器，仅在本页可用。" + String(error);
    console.warn(storageError);
  }
  try {
    previous = page.localStorage.getItem(historyKey) ?? "";
    verbose = page.localStorage.getItem(verboseKey) === "on";
  } catch (error) { storageFailed(error); }

  function flush() {
    if (storageError || (!lines.length && !latestError)) return;
    try {
      page.localStorage.setItem(historyKey, text());
      nextWrite = performance.now() + 2000;
    } catch (error) { storageFailed(error); }
  }

  function record(message: string, immediate = true) {
    const line = new Date().toISOString() + " " + message;
    lines.push(line);
    // 只保留最近的文本，避免调试工具持有历史行情对象。
    if (lines.length > 60) lines.shift();
    if (verbose) console.info("[游戏运行]", line);
    if (immediate || performance.now() >= nextWrite) flush();
  }

  function market(snapshot: Progress, kind: string, setup = DEFAULT_SETUP) {
    timing = setup;
    // 只复制三个数字，不保留整份 snapshot。
    latest = { day: snapshot.day, tick: snapshot.tick, seq: snapshot.seq };
    const now = performance.now();
    const boundary = kind !== "tick-batch";
    if (!boundary && !verbose && now < nextSample) return;
    let memory = "";
    if (boundary || now >= nextSample) {
      nextSample = now + 5000;
      const heap = (page.performance as Performance & { memory?: { usedJSHeapSize: number } }).memory;
      if (heap) memory = ` · JS 堆 ${Math.round(heap.usedJSHeapSize / 1048576)} MiB`;
    }
    record(kind + " · " + describe(latest) + memory, boundary);
  }

  function failure(message: string) {
    latestError = [new Date().toISOString() + " 最近异常", message, latest && describe(latest)].filter(Boolean).join("\n");
    console.error("[游戏运行]", latestError);
    flush();
  }

  function listen(show?: (message: string) => void) {
    function report(message: string) {
      failure(message);
      show?.(text());
    }
    function onError(event: ErrorEvent) {
      const where = errorLocation({ filename: event.filename, lineno: event.lineno, colno: event.colno });
      report(["前端页面异常", event.message, where, errorLocation(event.error)].filter(Boolean).join("\n"));
    }
    function onRejection(event: PromiseRejectionEvent) {
      const reason: unknown = event.reason;
      const message = reason instanceof Error ? reason.message : typeof reason === "string" ? reason : "非 Error 异常";
      report(["前端未处理的 Promise 异常", message, errorLocation(reason)].filter(Boolean).join("\n"));
    }
    page.addEventListener("error", onError);
    page.addEventListener("unhandledrejection", onRejection);
    page.addEventListener("pagehide", flush);
    return () => {
      page.removeEventListener("error", onError);
      page.removeEventListener("unhandledrejection", onRejection);
      page.removeEventListener("pagehide", flush);
    };
  }

  return {
    previous, listen, market, text, record, failure,
    get progress() { return latest && describe(latest); },
    get storageError() { return storageError; },
    get verbose() { return verbose; },
    setVerbose(enabled: boolean) {
      verbose = enabled;
      try { page.localStorage.setItem(verboseKey, enabled ? "on" : "off"); }
      catch (error) { storageFailed(error); }
    },
  };
}

export let runtimeLog: ReturnType<typeof createRuntimeLog> | undefined;

export function startRuntimeLog(page: Window) {
  runtimeLog = createRuntimeLog(page);
}
