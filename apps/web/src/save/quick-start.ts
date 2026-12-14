import { validateDayEndArchive } from "./day-end-candidate.ts";
import { parseSetup } from "./schema/market.ts";
import type { StrictSaveEnvelope } from "./schema/root.ts";

export type QuickStart = Pick<StrictSaveEnvelope, "setup" | "seed"> & { readonly json: string };
export type InitialArchive = StrictSaveEnvelope | QuickStart;

// 归档 Worker 直接保存 Rust 编码的 SaveSlot。启动时只取页面所需字段，原文交给 Rust 解码，避免跨线程复制整棵对象树。
export function decodeQuickStart(json: string): QuickStart {
  const slot = validateDayEndArchive(JSON.parse(json));
  return { setup: parseSetup(slot.setup, "setup"), seed: slot.seed, json };
}
