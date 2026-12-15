import type { CodedEvent } from "../host/protocol/stock-identity.ts";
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
  let latestOpening = "";
  const text = () => [latestError, latestOpening, ...lines].filter(Boolean).join("\n");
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
    if (storageError || (!lines.length && !latestError && !latestOpening)) return;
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

  function opening(day: number, events: readonly CodedEvent[]) {
    const rows: string[] = [];
    for (const event of events) {
      if (!("AuctionCompleted" in event)) continue;
      const { phase, code, clearing_price, matched_volume, opening_book: book } = event.AuctionCompleted;
      if (phase !== "CallAuction") continue;
      if (matched_volume === 0 || clearing_price === null) {
        rows.push(code + " 集合竞价未成交");
        continue;
      }
      const price = Number(clearing_price);
      const result = "实际成交 " + matched_volume + " 股";
      if (!book) {
        rows.push(code + " 开盘价 " + (price / 100).toFixed(2) + " 元，" + result + "，缺少清算前申报数据");
        continue;
      }
      const reference = Number(book.reference);
      const change = (price - reference) / reference * 100;
      const gap = change === 0 ? "平开" : (change > 0 ? "高开 " : "低开 ") + Math.abs(change).toFixed(2) + "%";
      const atReference = Math.min(book.buy_at_reference, book.sell_at_reference);
      const atOpen = Math.min(book.buy_at_open, book.sell_at_open);
      const pressure = book.buy_at_reference > book.sell_at_reference ? "买量较多" :
        book.buy_at_reference < book.sell_at_reference ? "卖量较多" : "买卖量相等";
      rows.push([
        code + " " + gap + "，" + result,
        "参考价 " + (reference / 100).toFixed(2) + " 元：买 " + book.buy_at_reference + " 股，卖 " + book.sell_at_reference + " 股",
        "开盘价 " + (price / 100).toFixed(2) + " 元：买 " + book.buy_at_open + " 股，卖 " + book.sell_at_open + " 股",
        "参考价处" + pressure + "，按限价可配对上限 " + atReference + " 股，开盘价处 " + atOpen + " 股",
        "开盘价可参与申报中最大单笔买 " + book.largest_buy_at_open + " 股，卖 " + book.largest_sell_at_open + " 股",
      ].join("\n"));
    }
    if (!rows.length) return;
    latestOpening = ["第 " + (day + 1) + " 个交易日 · 开盘集合竞价复盘",
      "清算前按各价位累计买入限价不低于该价、卖出限价不高于该价的有效申报。集合竞价优先选择能实现最大成交量的价格。",
      ...rows].join("\n");
    if (verbose) console.info("[游戏运行]", latestOpening);
    flush();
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
    previous, listen, market, opening, text, record, failure,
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
