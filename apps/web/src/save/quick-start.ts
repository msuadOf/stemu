import { validateDayEndArchive } from "./day-end-candidate.ts";
import { parseSetup } from "./schema/market.ts";
import type { StrictSaveEnvelope } from "./schema/root.ts";

export type QuickStart = Pick<StrictSaveEnvelope, "setup" | "seed"> & { readonly json: string };
// Blob 由 IndexedDB 和 MessagePort 共享，只有引擎 Worker 展开正文。
export type PackedQuickStart = Pick<StrictSaveEnvelope, "setup" | "seed"> & {
  readonly compressed: Blob;
  // 旧页仅供显式导出。最后一页仍在启动正文中，下一次日结才转入旧页。
  readonly receiptPages?: readonly Blob[];
  readonly receiptTail?: Blob;
};
export type InitialArchive = StrictSaveEnvelope | QuickStart | PackedQuickStart;

export async function decompressArchive(compressed: Blob): Promise<string> {
  try {
    return await new Response(compressed.stream().pipeThrough(new DecompressionStream("gzip"))).text();
  } catch (cause) {
    throw new Error("解压浏览器存档失败", { cause });
  }
}

// 旧快速槽没有独立的启动参数，仍从原文提取。
export function decodeQuickStart(json: string): QuickStart {
  const slot = validateDayEndArchive(JSON.parse(json));
  return { setup: parseSetup(slot.setup, "setup"), seed: slot.seed, json };
}

// 逐页展开，只在请求完整存档时恢复早期交割单。玩家交割单始终在正文内。
export async function withReceiptPages<T extends { personal_trade_confirmations: Record<string, unknown[]> }>(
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
  for (const page of pages) append(JSON.parse(await decompressArchive(page)));
  append(slot.personal_trade_confirmations);
  return { ...slot, personal_trade_confirmations: history };
}

export async function unpackArchive(body: PackedQuickStart): Promise<unknown> {
  const slot = JSON.parse(await decompressArchive(body.compressed));
  return withReceiptPages(slot, body.receiptPages ?? []);
}

export async function fullArchiveJson(body: PackedQuickStart): Promise<string> {
  if (!body.receiptPages?.length) return decompressArchive(body.compressed);
  return JSON.stringify(await unpackArchive(body));
}
