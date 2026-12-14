import type { Page } from "@playwright/test";
import { SAVE_DATABASE, SAVE_OBJECT_STORE, QUICK_SAVE_KEY } from "../src/save/save-storage-keys.ts";

export async function readQuickArchive(page: Page, requirePacked = false): Promise<string | null> {
  // 此函数在浏览器执行；Node 侧 E2E tsconfig 不引入整套 DOM 全局类型。
  return page.evaluate<string | null>(`(([databaseName, storeName, key]) => new Promise((resolve, reject) => {
    indexedDB.databases().then(databases => {
      if (!databases.some(database => database.name === databaseName)) { resolve(null); return; }
      const opening = indexedDB.open(databaseName, 1);
      opening.onerror = () => reject(opening.error);
      opening.onsuccess = () => {
        const database = opening.result;
        const transaction = database.transaction(storeName, "readonly");
        const request = transaction.objectStore(storeName).get(key);
        let value = null;
        request.onsuccess = () => {
          if (request.result === undefined) value = null;
          else if (typeof request.result === "string" && !${requirePacked}) value = request.result;
          else if (request.result?.compressed instanceof Blob && request.result.setup && typeof request.result.seed === "string") value = request.result.compressed;
          else reject(new Error("快速槽缺少启动参数或压缩正文"));
        };
        transaction.oncomplete = () => {
          database.close();
          if (!(value instanceof Blob)) { resolve(value); return; }
          // 仅在测试边界转换，沿用 Node 端对实际日结正文的断言。
          const reader = new FileReader();
          reader.onerror = () => reject(reader.error);
          reader.onload = () => resolve("gzip:" + reader.result.split(",")[1]);
          reader.readAsDataURL(value);
        };
        transaction.onabort = () => { database.close(); reject(transaction.error); };
        transaction.onerror = () => { database.close(); reject(transaction.error); };
      };
    }, reject);
  }))(${JSON.stringify([SAVE_DATABASE, SAVE_OBJECT_STORE, QUICK_SAVE_KEY])})`);
}
