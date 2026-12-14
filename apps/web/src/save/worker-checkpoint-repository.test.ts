import assert from "node:assert/strict";
import { test } from "vitest";
import { gzipSaveCodec } from "../host/gzip-save-codec.ts";
import { chooseCheckpointWrite, WorkerCheckpointRepository } from "./worker-checkpoint-repository.ts";
import { QUICK_SAVE_KEY, SAVE_DATABASE } from "./save-storage-keys.ts";
import { parseSaveSlot } from "./save-schema.ts";
import { currentSaveFixture } from "./current-save-fixture.ts";

interface FakeRequest {
  result: unknown;
  onsuccess: (() => void) | null;
  oncomplete: (() => void) | null;
  error: Error | null;
}

function fakeFactory() {
  const entries = new Map<string, unknown>();
  function request(result: unknown): FakeRequest {
    return { result, onsuccess: null, oncomplete: null, error: null };
  }
  const database = {
    onclose: null as (() => void) | null,
    close() {},
    transaction() {
      const transaction = request(undefined);
      return Object.assign(transaction, {
        abort() { throw new Error("测试事务不应中止"); },
        objectStore() {
          return {
            get(key: string) {
              const read = request(entries.get(key));
              queueMicrotask(() => {
                read.onsuccess?.();
                queueMicrotask(() => transaction.oncomplete?.());
              });
              return read;
            },
            put(value: unknown, key: string) {
              entries.set(key, value);
              return request(key);
            },
          };
        },
      });
    },
  };
  const factory = {
    async databases() { return [{ name: SAVE_DATABASE, version: 1 }]; },
    open() {
      const opening = request(database);
      queueMicrotask(() => opening.onsuccess?.());
      return opening;
    },
  } as unknown as IDBFactory;
  return { factory, entries };
}

test("快速槽正文和递增的租约水位同一次事务写入", () => {
  const writes = chooseCheckpointWrite({ lease: "active", seq: "4" }, "active", 5n, "gzip:payload");
  assert.deepEqual(writes, [
    [QUICK_SAVE_KEY + ":writer", { lease: "active", seq: "5" }],
    [QUICK_SAVE_KEY, "gzip:payload"],
  ]);
});

test("恢复换代后旧写者和重复序列均不能覆盖快速槽", () => {
  const current = { lease: "new", seq: "20" };
  assert.equal(chooseCheckpointWrite(current, "old", 30n, "gzip:old"), null);
  assert.equal(chooseCheckpointWrite(current, "new", 20n, "gzip:duplicate"), null);
  assert.throws(() => chooseCheckpointWrite({ lease: "new", seq: "nan" }, "new", 21n, "gzip:broken"));
});

test("归档副实例在首次日结前不新建数据库", async () => {
  let queries = 0;
  const factory = {
    databases: async () => { queries++; return [{ name: "无关数据库", version: 1 }]; },
    open: () => { throw new Error("不存在的快速槽不得在启动时打开"); },
  } as unknown as IDBFactory;
  const repository = new WorkerCheckpointRepository(factory, "initial", gzipSaveCodec);
  await repository.activate();
  await repository.close();
  assert.equal(queries, 1);
});

test("快速槽写入只读取一次已解析存档的根 snapshot", async () => {
  const fixture = currentSaveFixture();
  const parsed = parseSaveSlot(fixture);
  let snapshotReads = 0;
  const counted = new Proxy(parsed, {
    get(target, key, receiver) {
      if (key === "snapshot") snapshotReads += 1;
      return Reflect.get(target, key, receiver);
    },
  });
  const fake = fakeFactory();
  const repository = new WorkerCheckpointRepository(fake.factory, "active", {
    encode: async (text) => text,
    decode: async (text) => text,
  });
  await repository.activate();
  assert.equal(await repository.write(1n, counted), true);
  assert.equal(snapshotReads, 1);
  await repository.close();
});

test("快速槽保持序号递增、租约换代和旧写者拒绝语义", async () => {
  const fake = fakeFactory();
  const repository = new WorkerCheckpointRepository(fake.factory, "active", {
    encode: async (text) => text,
    decode: async (text) => text,
  });
  const oldWriter = new WorkerCheckpointRepository(fake.factory, "active", {
    encode: async (text) => text,
    decode: async (text) => text,
  });
  await oldWriter.activate();
  assert.equal(await repository.write(1n, parseSaveSlot(currentSaveFixture())), true);
  assert.deepEqual(fake.entries.get(QUICK_SAVE_KEY + ":writer"), { lease: "active", seq: "1" });
  assert.equal(await repository.write(1n, parseSaveSlot(currentSaveFixture())), false);
  assert.equal(await repository.write(2n, parseSaveSlot(currentSaveFixture())), true, JSON.stringify([...fake.entries]));
  assert.deepEqual(fake.entries.get(QUICK_SAVE_KEY + ":writer"), { lease: "active", seq: "2" });
  const replacement = new WorkerCheckpointRepository(fake.factory, "new", {
    encode: async (text) => text,
    decode: async (text) => text,
  });
  await replacement.activate();
  assert.equal(await oldWriter.write(3n, parseSaveSlot(currentSaveFixture())), false);
  assert.deepEqual(fake.entries.get(QUICK_SAVE_KEY + ":writer"), { lease: "new", seq: "-1" });
  await replacement.close();
});

test("快速槽保留编码和存储错误文案", async () => {
  const fake = fakeFactory();
  const encodeFailure = new WorkerCheckpointRepository(fake.factory, "active", {
    encode: async () => { throw new Error("encode unavailable") },
    decode: async (text) => text,
  });
  await assert.rejects(encodeFailure.write(1n, parseSaveSlot(currentSaveFixture())), /写入浏览器存档失败：encode unavailable/)
  const storageFailure = new WorkerCheckpointRepository({
    databases: async () => [],
    open: () => { throw new Error("storage unavailable") },
  } as unknown as IDBFactory, "active", gzipSaveCodec)
  await assert.rejects(storageFailure.write(1n, parseSaveSlot(currentSaveFixture())), /写入浏览器存档失败：storage unavailable/)
});

test("首份日终档在同一事务认领空槽，但不能接管另一副实例已经认领的槽", () => {
  assert.equal(chooseCheckpointWrite(undefined, "initial", 5n, "gzip:payload"), null);
  assert.deepEqual(chooseCheckpointWrite(undefined, "initial", 5n, "gzip:payload", true), [
    [QUICK_SAVE_KEY + ":writer", { lease: "initial", seq: "5" }],
    [QUICK_SAVE_KEY, "gzip:payload"],
  ]);
  assert.equal(chooseCheckpointWrite({ lease: "other", seq: "-1" }, "initial", 5n, "gzip:payload", true), null);
});

test("Rust 日终 JSON 原文只压缩一次，保留原有快速槽读取格式和写入顺序", async () => {
  const fake = fakeFactory();
  const writer = new WorkerCheckpointRepository(fake.factory, "rust", gzipSaveCodec);
  await writer.activate();
  const text = JSON.stringify(currentSaveFixture(), null, 2);
  assert.equal(await writer.writeJson(8n, text), true);
  assert.equal(await writer.writeJson(7n, "旧档"), false);
  const gzip = String(fake.entries.get(QUICK_SAVE_KEY));
  assert.ok(gzip.startsWith("gzip:"));
  assert.equal(await gzipSaveCodec.decode(gzip.slice(5)), text);
  await writer.close();
});
