import { CompressedIndexedDbSaveRepository, IndexedDbSaveStorage, QUICK_SAVE_KEY } from "../save/indexed-db-save-repository.ts";
import { gzipSaveCodec } from "./gzip-save-codec.ts";
import { localPreferenceStorage } from "./browser-storage.ts";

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
  const archive = await browserRepository().loadQuickStart();
  if (archive === null) return null;
  console.info("[游戏启动] 快速槽已准备好", Math.round(performance.now() - start), "ms");
  return archive;
}

export async function readDesktopStartupSave(): Promise<unknown> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke("load_desktop_archive");
}

// 启动菜单只查键，损坏或体积很大的存档也可以直接删除。
export function startupArchive(desktop: boolean) {
  return {
    async has() {
      if (desktop) {
        const { invoke } = await import("@tauri-apps/api/core");
        if (await invoke<boolean>("has_desktop_archive")) return true;
      }
      const storage = new IndexedDbSaveStorage(window.indexedDB);
      try {
        return await storage.hasQuickSave() || localPreferenceStorage().getItem(QUICK_SAVE_KEY) !== null;
      } finally { await storage.close(); }
    },
    async remove() {
      // 先清理旧版读档来源，避免删除当前槽后重新读出更早的存档。
      const storage = new IndexedDbSaveStorage(window.indexedDB);
      try {
        window.localStorage.removeItem(QUICK_SAVE_KEY);
        if (await storage.hasQuickSave()) await storage.deleteQuickSave();
      } finally { await storage.close(); }
      if (desktop) {
        const { invoke } = await import("@tauri-apps/api/core");
        await invoke("delete_desktop_archive");
      }
    },
  };
}
