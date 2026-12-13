import { CompressedIndexedDbSaveRepository } from "../save/indexed-db-save-repository.ts";
import { gzipSaveCodec } from "./gzip-save-codec.ts";
import { localPreferenceStorage } from "./browser-storage.ts";
import { decodeQuickStart } from "../save/quick-start.ts";

let repository: CompressedIndexedDbSaveRepository | null = null;

function browserRepository() {
  if (typeof window === "undefined") throw new Error("浏览器存储在当前运行环境不可用");
  repository ??= new CompressedIndexedDbSaveRepository(window.indexedDB, {
    getItem: key => localPreferenceStorage().getItem(key),
  }, gzipSaveCodec);
  return repository;
}

export function readLegacyBrowserSave() {
  return browserRepository().load();
}

export async function readQuickStart() {
  const start = performance.now();
  const json = await browserRepository().loadJson();
  if (json === null) return null;
  console.info("[游戏启动] 快速槽读取和解压完成", Math.round(performance.now() - start), "ms");
  const archive = decodeQuickStart(json);
  console.info("[游戏启动] 快速槽已准备好", Math.round(performance.now() - start), "ms");
  return archive;
}

export async function readDesktopStartupSave(): Promise<unknown> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke("load_desktop_archive");
}
