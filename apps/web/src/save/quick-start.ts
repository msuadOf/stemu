import { validateDayEndArchive } from "./day-end-candidate.ts";
import { parseSetup } from "./schema/market.ts";
import type { StrictSaveEnvelope } from "./schema/root.ts";

export type HistoryCursor = { readonly series: string; readonly length: number };
export type HistoryPages = readonly Blob[] | HistoryCursor;
export type ReadHistory = (cursor: HistoryCursor) => Promise<readonly Blob[]>;

export async function historyPages(pages: HistoryPages = [], read?: ReadHistory): Promise<readonly Blob[]> {
  if (!("series" in pages)) return pages;
  if (!pages.length) return [];
  if (!read) throw new Error("存档缺少历史页读取器");
  return read(pages);
}

export type QuickStart = Pick<StrictSaveEnvelope, "setup" | "seed"> & { readonly json: string };
// Blob 由 IndexedDB 和 MessagePort 共享，只有引擎 Worker 展开正文。
export type PackedQuickStart = Pick<StrictSaveEnvelope, "setup" | "seed"> & {
  readonly compressed: Blob;
  // 旧格式为交割页数组。新格式引用独立历史页，尾页仍包含在启动正文中。
  readonly receiptPages?: HistoryPages;
  readonly receiptTail?: Blob;
};
export type InitialArchive = StrictSaveEnvelope | QuickStart | PackedQuickStart;

export async function decompressArchive(compressed: Blob): Promise<string> {
  try {
    // Edge 的 Response.text 会把本地流异常改写成 Failed to fetch。
    const reader = compressed.stream().pipeThrough(new DecompressionStream("gzip"))
      .pipeThrough(new TextDecoderStream()).getReader();
    let json = "";
    while (true) {
      const { done, value } = await reader.read();
      if (done) return json;
      json += value;
    }
  } catch (cause) {
    const detail = cause instanceof Error ? `${cause.name}: ${cause.message}` : String(cause);
    throw new Error(`解压浏览器存档失败（压缩数据 ${compressed.size} 字节）：${detail}`, { cause });
  }
}

// 旧快速槽没有独立的启动参数，仍从原文提取。
export function decodeQuickStart(json: string): QuickStart {
  const slot = validateDayEndArchive(JSON.parse(json));
  return { setup: parseSetup(slot.setup, "setup"), seed: slot.seed, json };
}

type PlanEntry = StrictSaveEnvelope["plans"]["plans"][number];

function comparePlans(left: PlanEntry, right: PlanEntry): number {
  const a = ("Investor" in left ? left.Investor : left.IssuerRepurchase).plan_id;
  const b = ("Investor" in right ? right.Investor : right.IssuerRepurchase).plan_id;
  return Number(BigInt(a.owner) - BigInt(b.owner) || BigInt(a.sequence) - BigInt(b.sequence));
}

// 仅在完整导出时逐页合并交割单和终止计划。旧页只有按账户排列的交割单。
export async function withReceiptPages<T extends Pick<StrictSaveEnvelope, "plans" | "personal_trade_confirmations">>(
  slot: T, pages: readonly Blob[],
): Promise<T> {
  if (!pages.length) return slot;
  const history: Record<string, unknown[]> = {};
  function append(rows: Record<string, unknown[]>) {
    for (const [account, entries] of Object.entries(rows)) {
      const target = history[account] ??= [];
      for (const entry of entries) target.push(entry);
    }
  }
  const plans: PlanEntry[] = [];
  for (const page of pages) {
    const rows = JSON.parse(await decompressArchive(page));
    if ("plans" in rows) {
      append(rows.receipts);
      for (const plan of rows.plans) plans.push(plan);
    } else {
      append(rows);
    }
  }
  append(slot.personal_trade_confirmations);
  const result = { ...slot, personal_trade_confirmations: history };
  if (!plans.length) return result;
  for (const plan of slot.plans.plans) plans.push(plan);
  return { ...result, plans: { ...slot.plans, plans: plans.sort(comparePlans) } };
}

export async function unpackArchive(body: PackedQuickStart, read?: ReadHistory): Promise<unknown> {
  const slot = JSON.parse(await decompressArchive(body.compressed));
  return withReceiptPages(slot, await historyPages(body.receiptPages, read));
}

export async function fullArchiveJson(body: PackedQuickStart, read?: ReadHistory): Promise<string> {
  if (!body.receiptPages?.length) return decompressArchive(body.compressed);
  return JSON.stringify(await unpackArchive(body, read));
}
