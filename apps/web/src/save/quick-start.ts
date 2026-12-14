import { validateDayEndArchive } from "./day-end-candidate.ts";
import { parseSetup } from "./schema/market.ts";
import type { StrictSaveEnvelope } from "./schema/root.ts";

export type QuickStart = Pick<StrictSaveEnvelope, "setup" | "seed"> & { readonly json: string };
// Blob 由 IndexedDB 和 MessagePort 共享，只有引擎 Worker 展开正文。
export type PackedQuickStart = Pick<StrictSaveEnvelope, "setup" | "seed"> & { readonly compressed: Blob };
export type InitialArchive = StrictSaveEnvelope | QuickStart | PackedQuickStart;

export async function decompressArchive(compressed: Blob): Promise<string> {
  return new Response(compressed.stream().pipeThrough(new DecompressionStream("gzip"))).text();
}

// 旧快速槽没有独立的启动参数，仍从原文提取。
export function decodeQuickStart(json: string): QuickStart {
  const slot = validateDayEndArchive(JSON.parse(json));
  return { setup: parseSetup(slot.setup, "setup"), seed: slot.seed, json };
}
