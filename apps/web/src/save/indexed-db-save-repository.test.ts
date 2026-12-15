import assert from "node:assert/strict";
import { test, vi } from "vitest";
import { CompressedIndexedDbSaveRepository, IndexedDbSaveStorage, QUICK_SAVE_KEY, SAVE_DATABASE } from "./indexed-db-save-repository.ts";
import { currentSaveFixture } from "./current-save-fixture.ts";
import { parseSaveSlot } from "./save-schema.ts";

vi.stubGlobal("IDBKeyRange", { bound: (lower: string, upper: string) => ({ lower, upper }) });

interface FakeRequest {
  result: unknown;
  onsuccess: (() => void) | null;
  onerror: (() => void) | null;
  onabort: (() => void) | null;
  oncomplete: (() => void) | null;
  error: Error | null;
}

function fakeFactory(options: {
  absent?: boolean;
  beforeOpen?: () => void;
  beforePut?: () => void;
  putError?: Error;
  commitError?: Error;
} = {}) {
  const entries = new Map<string, unknown>();
  let commits = 0;
  let opens = 0;
  let closed = false;
  function request(result: unknown): FakeRequest {
    return { result, onsuccess: null, onerror: null, onabort: null, oncomplete: null, error: null };
  }
  const database = {
    onclose: null as (() => void) | null,
    close() { closed = true; },
    transaction() {
      if (closed) throw new Error("数据库连接已关闭");
      const transaction = request(undefined);
      let aborted = false;
      const deletions = new Set<string>();
      let write: { key: string; value: string } | null = null;
      return Object.assign(transaction, {
        abort() {
          aborted = true;
          queueMicrotask(() => transaction.onabort?.());
        },
        commit() {
          if (options.commitError) throw options.commitError;
          if (write === null) throw new Error("测试事务缺少 put");
          for (const key of deletions) entries.delete(key);
          entries.set(write.key, write.value);
          commits += 1;
          queueMicrotask(() => transaction.oncomplete?.());
        },
        objectStore() {
          return {
            get(key: string) {
              const read = request(entries.get(key));
              queueMicrotask(() => {
                read.onsuccess?.();
                if (!aborted) transaction.oncomplete?.();
              });
              return read;
            },
            delete(range: string | IDBKeyRange) {
              if (typeof range === "string") deletions.add(range);
              else for (const key of entries.keys()) if (key >= range.lower && key <= range.upper) deletions.add(key);
            },
            put(value: string, key: string) {
              write = { key, value };
              const put = request(key);
              queueMicrotask(() => {
                options.beforePut?.();
                if (options.putError) {
                  transaction.error = options.putError;
                  transaction.onerror?.();
                  transaction.onabort?.();
                } else put.onsuccess?.();
              });
              return put;
            },
          };
        },
      });
    },
  };
  const factory = {
    async databases() { return options.absent && opens === 0 ? [] : [{ name: SAVE_DATABASE, version: 1 }]; },
    open() {
      opens += 1;
      const opening = request(database);
      queueMicrotask(() => { closed = false; options.beforeOpen?.(); opening.onsuccess?.(); });
      return opening;
    },
  } as unknown as IDBFactory;
  return { factory, entries, commits: () => commits, opens: () => opens,
    unexpectedClose() { closed = true; database.onclose?.(); } };
}

const slot = parseSaveSlot(currentSaveFixture());
const encoded = `gzip:${JSON.stringify(slot)}`;
const codec = { encode: async (text: string) => text, decode: async (text: string) => text };

test("快速槽事务写入 IndexedDB，LocalStorage 容量错误不能影响保存和恢复", async () => {
  const fake = fakeFactory();
  const repository = new CompressedIndexedDbSaveRepository(fake.factory, {
    getItem: () => { throw new Error("不应读取旧槽"); },
  }, codec);
  assert.equal(await repository.save(slot), true);
  assert.equal(fake.commits(), 1);
  assert.equal(fake.entries.get(QUICK_SAVE_KEY), encoded);
  assert.deepEqual(await repository.load(), slot);
  await assert.rejects(repository.loadQuickStart(), /没有已完成的日终结算/);
  const json = JSON.stringify({ ...slot, civil_clock: { ...slot.civil_clock, settled_through: "2029-12-31" } });
  fake.entries.set(QUICK_SAVE_KEY, "gzip:" + json);
  assert.deepEqual(await repository.loadQuickStart(), { setup: slot.setup, seed: slot.seed, json });
});

test("新库无槽时只读已有同格式 LocalStorage 档，不在启动时复制写盘", async () => {
  const fake = fakeFactory();
  let reads = 0;
  const repository = new CompressedIndexedDbSaveRepository(fake.factory, {
    getItem: () => { reads += 1; return encoded; },
  }, codec);
  assert.deepEqual(await repository.load(), slot);
  assert.equal(reads, 1);
  assert.equal(fake.entries.size, 0);
  assert.equal(fake.commits(), 0);
});

test("全新游戏读档检查不创建快速槽数据库", async () => {
  const fake = fakeFactory({ absent: true });
  const repository = new CompressedIndexedDbSaveRepository(fake.factory, { getItem: () => encoded }, codec);
  assert.deepEqual(await repository.load(), slot);
  assert.equal(fake.opens(), 0);
});

test("IndexedDB 坏档不会退回旧 LocalStorage 档掩盖损坏", async () => {
  const fake = fakeFactory();
  fake.entries.set(QUICK_SAVE_KEY, "bad archive");
  const repository = new CompressedIndexedDbSaveRepository(fake.factory, {
    getItem: () => { throw new Error("坏档不能回退旧槽"); },
  }, codec);
  await assert.rejects(repository.load(), /缺少 gzip:/);
  fake.entries.set(QUICK_SAVE_KEY, 42);
  await assert.rejects(repository.load(), /快速槽内容必须是压缩存档字符串/);
});

test("等待开库期间变更 Session generation 不启动写事务", async () => {
  let current = true;
  const fake = fakeFactory({ beforeOpen: () => { current = false; } });
  fake.entries.set(QUICK_SAVE_KEY, "previous");
  const storage = new IndexedDbSaveStorage(fake.factory);
  assert.equal(await storage.setItem(QUICK_SAVE_KEY, "new", () => current), false);
  assert.equal(fake.entries.get(QUICK_SAVE_KEY), "previous");
  assert.equal(fake.commits(), 0);
});

test("put 完成前旧 Session 失效时 abort 事务，保留原有效快速槽", async () => {
  let current = true;
  const fake = fakeFactory({ beforePut: () => { current = false; } });
  fake.entries.set(QUICK_SAVE_KEY, "previous");
  const storage = new IndexedDbSaveStorage(fake.factory);
  assert.equal(await storage.setItem(QUICK_SAVE_KEY, "new", () => current), false);
  assert.equal(fake.entries.get(QUICK_SAVE_KEY), "previous");
  assert.equal(fake.commits(), 0);
});

test("IndexedDB quota 和 commit 失败均显式报错，保留原有效快速槽", async () => {
  for (const options of [{ putError: new Error("IndexedDB quota") }, { commitError: new Error("commit unavailable") }]) {
    const fake = fakeFactory(options);
    fake.entries.set(QUICK_SAVE_KEY, "previous");
    const storage = new IndexedDbSaveStorage(fake.factory);
    await assert.rejects(storage.setItem(QUICK_SAVE_KEY, "new", () => true), /IndexedDB quota|commit unavailable/);
    assert.equal(fake.entries.get(QUICK_SAVE_KEY), "previous");
    assert.equal(fake.commits(), 0);
  }
});

test("数据库连接意外关闭后下一次显式操作重新开库", async () => {
  const fake = fakeFactory();
  const storage = new IndexedDbSaveStorage(fake.factory);
  assert.equal(await storage.setItem(QUICK_SAVE_KEY, "previous", () => true), true);
  fake.unexpectedClose();
  assert.equal(await storage.getItem(QUICK_SAVE_KEY), "previous");
  assert.equal(fake.opens(), 2);
  assert.equal(await storage.setItem(QUICK_SAVE_KEY, "new", () => true), true);
  assert.equal(await storage.getItem(QUICK_SAVE_KEY), "new");
});

test("快速启动只读开局参数，显式读档仍解压和解析全部正文", async () => {
  const fake = fakeFactory();
  const compressed = await new Response(new Blob([JSON.stringify(slot)]).stream().pipeThrough(new CompressionStream("gzip"))).blob();
  const packed = { setup: slot.setup, seed: slot.seed, compressed };
  fake.entries.set(QUICK_SAVE_KEY, packed);
  const repository = new CompressedIndexedDbSaveRepository(fake.factory, { getItem: () => null }, codec);
  assert.deepEqual(await repository.loadQuickStart(), packed);
  assert.deepEqual(await repository.load(), slot);
  fake.entries.set(QUICK_SAVE_KEY, { ...packed, compressed: new Blob(["坏正文"]) });
  assert.equal((await repository.loadQuickStart())?.seed, slot.seed);
  await assert.rejects(repository.load(), /解压/);
  fake.entries.set(QUICK_SAVE_KEY, { compressed });
  await assert.rejects(repository.loadQuickStart(), /开局参数/);
});


test("替换快速槽成功才清理历史页和旧写者，保留其他槽", async () => {
  for (const current of [false, true]) {
    const fake = fakeFactory();
    const history = QUICK_SAVE_KEY + ":history:old:0";
    const writer = QUICK_SAVE_KEY + ":writer";
    for (const key of [history, writer, "other"]) fake.entries.set(key, "original");
    const storage = new IndexedDbSaveStorage(fake.factory);
    let opened = false;
    assert.equal(await storage.setItem(QUICK_SAVE_KEY, "new", () => {
      if (opened) return current;
      opened = true;
      return true;
    }), current);
    assert.equal(fake.entries.has(history), !current);
    assert.equal(fake.entries.has(writer), !current);
    assert.equal(fake.entries.get("other"), "original");
    await storage.close();
  }
});
