import type { HistoryCursor, PackedQuickStart } from "./quick-start.ts";
import { CompressedSaveRepository, type AsyncSaveStorage, type SaveCompressionCodec } from "./save-repository.ts";

import { HISTORY_PREFIX, SAVE_DATABASE, SAVE_OBJECT_STORE, QUICK_SAVE_KEY } from "./save-storage-keys.ts";
export { SAVE_DATABASE, SAVE_OBJECT_STORE, QUICK_SAVE_KEY } from "./save-storage-keys.ts";

export function historyRange(series?: string): IDBKeyRange {
  const prefix = series === undefined ? HISTORY_PREFIX : HISTORY_PREFIX + series + ":";
  return IDBKeyRange.bound(prefix, prefix + "\uffff");
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export class IndexedDbSaveStorage implements AsyncSaveStorage {
  private connection: Promise<IDBDatabase> | null = null;
  private readonly factory: IDBFactory;
  private readonly database: string;

  constructor(factory: IDBFactory, database = SAVE_DATABASE) {
    if (factory === undefined || factory === null) throw new Error("当前浏览器不支持 IndexedDB，无法保存本地快速槽");
    this.factory = factory;
    this.database = database;
  }

  private open(): Promise<IDBDatabase> {
    if (this.connection !== null) return this.connection;
    const pending = new Promise<IDBDatabase>((resolve, reject) => {
      const request = this.factory.open(this.database, 1);
      let blocked = false;
      request.onupgradeneeded = () => {
        request.result.createObjectStore(SAVE_OBJECT_STORE);
      };
      request.onblocked = () => {
        blocked = true;
        reject(new Error("IndexedDB 存档库被其他窗口阻塞，请关闭其他游戏窗口后重试"));
      };
      request.onerror = () => reject(new Error(`打开 IndexedDB 存档库失败：${describe(request.error)}`));
      request.onsuccess = () => {
        const database = request.result;
        if (blocked) { database.close(); return; }
        database.onversionchange = () => {
          database.close();
          if (this.connection === connection) this.connection = null;
        };
        database.onclose = () => { if (this.connection === connection) this.connection = null; };
        resolve(database);
      };
    });
    const connection = pending.catch((error: unknown) => {
      if (this.connection === connection) this.connection = null;
      throw error;
    });
    this.connection = connection;
    return connection;
  }

  async close(): Promise<void> {
    const connection = this.connection;
    this.connection = null;
    if (connection !== null) (await connection).close();
  }

  async hasQuickSave(): Promise<boolean> {
    if (!(await this.factory.databases()).some(db => db.name === this.database)) return false;
    const database = await this.open();
    return new Promise((resolve, reject) => {
      const tx = database.transaction(SAVE_OBJECT_STORE, "readonly");
      const count = tx.objectStore(SAVE_OBJECT_STORE).count(QUICK_SAVE_KEY);
      tx.oncomplete = () => resolve(count.result > 0);
      tx.onabort = () => reject(new Error(`查询快速槽失败：${describe(tx.error)}`));
    });
  }

  /** 换代与回收中断预演共用同一事务，防止另一个标签页刚交付的历史被误删。 */
  async claimQuickWriter(
    lease: string,
    action: { type: "activate"; expected?: HistoryCursor } | { type: "begin"; allowInitialClaim: boolean },
  ): Promise<boolean> {
    const database = await this.open();
    return new Promise((resolve, reject) => {
      const tx = database.transaction(SAVE_OBJECT_STORE, "readwrite");
      const store = tx.objectStore(SAVE_OBJECT_STORE);
      const published = store.get(QUICK_SAVE_KEY);
      const writerKey = QUICK_SAVE_KEY + ":writer";
      const writer = store.get(writerKey);
      let claimed = false;
      // 同一事务内请求按提交顺序完成，此处可以一并读取正式游标和旧 writer。
      writer.onsuccess = () => {
        const pages = (published.result as PackedQuickStart | undefined)?.receiptPages;
        const current = pages && "series" in pages ? pages : undefined;
        const previous = writer.result;
        if (action.type === "begin") {
          // 首次认领还须在事务内确认没有其他窗口写入正文。
          if (previous === undefined) {
            if (!action.allowInitialClaim || published.result !== undefined) return;
          } else if (previous?.lease !== lease || previous.seq !== "-1" || previous.initializing === true) return;
          store.put({ lease, seq: "-1", initializing: true }, writerKey);
          claimed = true;
          return;
        }
        const expected = action.expected;
        if (expected && (current?.series !== expected.series || current.length !== expected.length)) return;
        if (previous?.initializing === true && typeof previous.lease === "string"
            && previous.lease !== current?.series && previous.candidate?.receiptPages?.series === previous.lease) {
          store.delete(historyRange(previous.lease));
        }
        store.put({ lease, seq: "-1" }, writerKey);
        claimed = true;
      };
      tx.oncomplete = () => resolve(claimed);
      tx.onabort = () => reject(new Error(`快速槽写入租约接管失败：${describe(tx.error)}`));
    });
  }

  async deleteQuickSave(): Promise<void> {
    const database = await this.open();
    return new Promise((resolve, reject) => {
      const tx = database.transaction(SAVE_OBJECT_STORE, "readwrite");
      const slots = tx.objectStore(SAVE_OBJECT_STORE);
      slots.delete(historyRange());
      slots.delete(QUICK_SAVE_KEY);
      slots.delete(QUICK_SAVE_KEY + ":writer");
      tx.oncomplete = () => resolve();
      tx.onabort = () => reject(new Error(`删除快速槽失败：${describe(tx.error)}`));
    });
  }

  async readHistory({ series, length }: HistoryCursor): Promise<readonly Blob[]> {
    const database = await this.open();
    return new Promise((resolve, reject) => {
      const tx = database.transaction(SAVE_OBJECT_STORE, "readonly");
      const store = tx.objectStore(SAVE_OBJECT_STORE);
      const pages: Blob[] = [];
      for (let index = 0; index < length; index++) {
        const request = store.get(`${HISTORY_PREFIX}${series}:${index}`);
        request.onsuccess = () => {
          if (!(request.result instanceof Blob)) reject(new Error(`存档历史页 ${index} 缺失`));
          else pages[index] = request.result;
        };
      }
      tx.oncomplete = () => resolve(pages);
      tx.onabort = () => reject(new Error(`读取历史页失败：${describe(tx.error)}`));
    });
  }

  async getItem(key: string): Promise<string | PackedQuickStart | null> {
    // 首次读档检查不创建数据库；正常首日只在日结时写盘。
    if (this.connection === null && !(await this.factory.databases()).some(database => database.name === this.database)) return null;
    const database = await this.open();
    return new Promise((resolve, reject) => {
      const transaction = database.transaction(SAVE_OBJECT_STORE, "readonly");
      const request = transaction.objectStore(SAVE_OBJECT_STORE).get(key);
      let value: string | PackedQuickStart | null = null;
      let invalid: Error | null = null;
      request.onsuccess = () => {
        if (request.result === undefined) value = null;
        else if (typeof request.result === "string" || (request.result?.compressed instanceof Blob
          && request.result.setup != null && typeof request.result.seed === "string")) value = request.result;
        else {
          invalid = new Error("IndexedDB 快速槽内容必须是压缩存档字符串或带开局参数的 gzip Blob");
          transaction.abort();
        }
      };
      transaction.oncomplete = () => resolve(value);
      transaction.onabort = () => reject(invalid === null
        ? new Error(`读取 IndexedDB 快速槽事务中止：${describe(transaction.error)}`) : invalid);
      transaction.onerror = () => reject(new Error(`读取 IndexedDB 快速槽失败：${describe(request.error === null ? transaction.error : request.error)}`));
    });
  }

  async setItem(key: string, value: string, isCurrent: () => boolean): Promise<boolean> {
    const database = await this.open();
    if (!isCurrent()) return false;
    return new Promise((resolve, reject) => {
      const transaction = database.transaction(SAVE_OBJECT_STORE, "readwrite");
      const store = transaction.objectStore(SAVE_OBJECT_STORE);
      if (key === QUICK_SAVE_KEY) {
        store.delete(historyRange());
        store.delete(QUICK_SAVE_KEY + ":writer");
      }
      const request = store.put(value, key);
      let obsolete = false;
      request.onsuccess = () => {
        // 压缩、开库与 put 都可能异步等待；提交前再检查 Session generation。
        // commit 是成功写入的线性化点，abort 则保留上一份有效快速槽。
        try {
          if (!isCurrent()) {
            obsolete = true;
            transaction.abort();
          } else transaction.commit();
        } catch (error) {
          let message = `${obsolete ? "中止" : "提交"} IndexedDB 快速槽失败：${describe(error)}`;
          obsolete = false;
          try { transaction.abort(); }
          catch (abortError) { message += `；中止事务也失败：${describe(abortError)}`; }
          reject(new Error(message));
        }
      };
      transaction.oncomplete = () => resolve(true);
      transaction.onabort = () => obsolete ? resolve(false)
        : reject(new Error(`写入 IndexedDB 快速槽事务中止：${describe(transaction.error)}`));
      transaction.onerror = () => reject(new Error(`写入 IndexedDB 快速槽失败：${describe(request.error === null ? transaction.error : request.error)}`));
    });
  }
}

export class CompressedIndexedDbSaveRepository extends CompressedSaveRepository {
  constructor(factory: IDBFactory, priorStorage: Pick<Storage, "getItem">,
    codec: SaveCompressionCodec, database = SAVE_DATABASE) {
    const storage = new IndexedDbSaveStorage(factory, database);
    super({
      readHistory: cursor => storage.readHistory(cursor),
      async getItem(key) {
        const current = await storage.getItem(key);
        // 仅在新库尚无快速槽时读取已有的同格式槽；坏档或开库失败仍显式报错。
        return current === null ? priorStorage.getItem(key) : current;
      },
      setItem: (key, value, isCurrent) => storage.setItem(key, value, isCurrent),
    }, codec, QUICK_SAVE_KEY);
  }
}
