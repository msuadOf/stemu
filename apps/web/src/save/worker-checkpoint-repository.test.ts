import assert from "node:assert/strict";
import { test, vi } from "vitest";
import { decompressArchive, type PackedQuickStart } from "./quick-start.ts";
import { beginInitialization, commitInitialization, chooseCheckpointWrite, readArchivedJson, WorkerCheckpointRepository } from "./worker-checkpoint-repository.ts";
import { QUICK_SAVE_KEY, SAVE_DATABASE } from "./save-storage-keys.ts";
import { parseSaveSlot } from "./save-schema.ts";
import { currentSaveFixture } from "./current-save-fixture.ts";

vi.stubGlobal("IDBKeyRange", { bound: (lower: string, upper: string) => ({ lower, upper }) });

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
            delete(range: IDBKeyRange) {
              for (const key of entries.keys()) if (key >= range.lower && key <= range.upper) entries.delete(key);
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
  const repository = new WorkerCheckpointRepository(factory, "initial");
  await repository.activate();
  await repository.close();
  assert.equal(queries, 1);
});

const slot = parseSaveSlot(currentSaveFixture());
const json = JSON.stringify(slot, null, 2);
const chunks = [new TextEncoder().encode(json)];

test("归档仅使用独立的启动参数，正文原样压缩一次，不读取对象中的 snapshot", async () => {
  const fake = fakeFactory();
  const repository = new WorkerCheckpointRepository(fake.factory, "active");
  await repository.activate();
  const header = { setup: slot.setup, seed: slot.seed, get snapshot(): never { return assert.fail("不应再次遍历行情"); } };
  assert.equal(await repository.writeJson(1n, chunks, header, []), true);
  const stored = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
  assert.ok(stored.compressed instanceof Blob);
  assert.equal(stored.receiptTail, undefined);
  assert.equal(await decompressArchive(stored.compressed), json);
  await repository.close();
});

test("快速槽保持序号递增、租约换代和旧写者拒绝语义", async () => {
  const fake = fakeFactory();
  const repository = new WorkerCheckpointRepository(fake.factory, "active");
  const oldWriter = new WorkerCheckpointRepository(fake.factory, "active");
  await oldWriter.activate();
  assert.equal(await repository.writeJson(1n, chunks, slot), true);
  assert.deepEqual(fake.entries.get(QUICK_SAVE_KEY + ":writer"), { lease: "active", seq: "1" });
  assert.equal(await repository.writeJson(1n, chunks, slot), false);
  assert.equal(await repository.writeJson(2n, chunks, slot), true, JSON.stringify([...fake.entries]));
  assert.deepEqual(fake.entries.get(QUICK_SAVE_KEY + ":writer"), { lease: "active", seq: "2" });
  const replacement = new WorkerCheckpointRepository(fake.factory, "new");
  await replacement.activate();
  assert.equal(await oldWriter.writeJson(3n, chunks, slot), false);
  assert.deepEqual(fake.entries.get(QUICK_SAVE_KEY + ":writer"), { lease: "new", seq: "-1" });
  await replacement.close();
});

test("快速槽保留编码和存储错误文案", async () => {
  const fake = fakeFactory();
  const encodeFailure = new WorkerCheckpointRepository(fake.factory, "active", async () => { throw new Error("encode unavailable"); });
  await assert.rejects(encodeFailure.writeJson(1n, chunks, slot), /写入浏览器存档失败：encode unavailable/)
  const storageFailure = new WorkerCheckpointRepository({
    databases: async () => [],
    open: () => { throw new Error("storage unavailable") },
  } as unknown as IDBFactory, "active")
  await assert.rejects(storageFailure.writeJson(1n, chunks, slot), /写入浏览器存档失败：storage unavailable/)
});

test("首份日终档在同一事务认领空槽，但不能接管另一副实例已经认领的槽", () => {
  assert.equal(chooseCheckpointWrite(undefined, "initial", 5n, "gzip:payload"), null);
  assert.deepEqual(chooseCheckpointWrite(undefined, "initial", 5n, "gzip:payload", true), [
    [QUICK_SAVE_KEY + ":writer", { lease: "initial", seq: "5" }],
    [QUICK_SAVE_KEY, "gzip:payload"],
  ]);
  assert.equal(chooseCheckpointWrite({ lease: "other", seq: "-1" }, "initial", 5n, "gzip:payload", true), null);
});

test("快速槽原子保存启动参数与二进制正文，旧序号不能覆盖任何一项", async () => {
  const fake = fakeFactory();
  const writer = new WorkerCheckpointRepository(fake.factory, "blob");
  await writer.activate();
  assert.equal(await writer.writeJson(8n, chunks, slot), true);
  assert.equal(await writer.writeJson(7n, [new TextEncoder().encode("旧档")], { ...slot, seed: "9" }), false);
  const stored = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
  assert.deepEqual(stored.setup, slot.setup);
  assert.equal(stored.seed, slot.seed);
  assert.equal(await decompressArchive(stored.compressed), json);
  assert.equal((fake.entries.get(QUICK_SAVE_KEY + ":writer") as {seq: string}).seq, "8");
  await writer.close();
});

test("日结 JSON 分块跨越中文字符时，快速槽解压后仍逐字节一致", async () => {
  const fake = fakeFactory();
  const writer = new WorkerCheckpointRepository(fake.factory, "active");
  await writer.activate();
  const text = JSON.stringify({ name: "日结", slot });
  const bytes = new TextEncoder().encode(text);
  const split = bytes.findIndex(byte => byte >= 128) + 1;
  await writer.writeJson(1n, [bytes.slice(0, split), bytes.slice(split)], slot);
  const stored = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
  assert.equal(await decompressArchive(stored.compressed), text);
  await writer.close();
});

test("冷存档仅按同一写者和日结序号读取，换局后不能读到同序号的新局", async () => {
  const fake = fakeFactory();
  const writer = new WorkerCheckpointRepository(fake.factory, "first");
  await writer.activate();
  await writer.writeJson(8n, chunks, slot);
  assert.equal(await readArchivedJson(fake.factory, "first", 8n), json);
  await assert.rejects(readArchivedJson(fake.factory, "first", 7n), /序号/);
  const next = new WorkerCheckpointRepository(fake.factory, "next");
  await next.activate();
  await next.writeJson(8n, chunks, slot);
  await assert.rejects(readArchivedJson(fake.factory, "first", 8n), /写者/);
  await next.close();
  await writer.close();
});

test("换日和重启后快速槽只保留当日增量，导出按顺序补齐历史且不重复玩家交割单", async () => {
  const fake = fakeFactory();
  const day = (id: number) => [new TextEncoder().encode(JSON.stringify({
    personal_trade_confirmations: { 0: ["player"], 1: [id] },
  }))];
  const receipts = (id: number) => [new TextEncoder().encode(JSON.stringify({ 1: [id] }))];
  const writer = new WorkerCheckpointRepository(fake.factory, "one");
  await writer.activate();
  await writer.writeJson(1n, day(1), slot, receipts(1));
  await writer.writeJson(2n, day(2), slot, receipts(2));
  const body = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
  assert.deepEqual(JSON.parse(await decompressArchive(body.compressed)).personal_trade_confirmations[1], [2]);
  assert.deepEqual(JSON.parse(await readArchivedJson(fake.factory, "one", 2n)).personal_trade_confirmations, { 0: ["player"], 1: [1, 2] });
  await writer.close();
  const resumed = new WorkerCheckpointRepository(fake.factory, "two", undefined, body.receiptPages);
  await resumed.activate();
  // 重启时引擎恢复最后一页，第一次冻结含该页以及新成交。
  await resumed.writeJson(3n, day(2), slot, receipts(2));
  await resumed.writeJson(4n, day(3), slot, receipts(3));
  assert.deepEqual(JSON.parse(await readArchivedJson(fake.factory, "two", 4n)).personal_trade_confirmations, { 0: ["player"], 1: [1, 2, 3] });
  await resumed.close();
});

test("浏览器 Response.blob 抛出 Failed to fetch 时，分块正文与交割页仍能独立落盘", async () => {
  const fake = fakeFactory();
  const repository = new WorkerCheckpointRepository(fake.factory, "active");
  const original = Response.prototype.blob;
  Response.prototype.blob = async () => { throw new TypeError("Failed to fetch"); };
  try {
    await repository.activate();
    const bytes = new TextEncoder().encode('"成交"');
    const pieces = [bytes.slice(0, 2), bytes.slice(2)];
    assert.equal(await repository.writeJson(1n, pieces, slot, pieces), true);
    const stored = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
    assert.equal(await decompressArchive(stored.compressed), '"成交"');
    assert.equal(await decompressArchive(stored.receiptTail!), '"成交"');
  } finally {
    Response.prototype.blob = original;
    await repository.close();
  }
});

test("WASM 已流式压缩的正文直接入库，单次解压还原原始 JSON", async () => {
  const fake = fakeFactory();
  const repository = new WorkerCheckpointRepository(fake.factory, "active");
  await repository.activate();
  const gzip = new Blob(chunks).stream().pipeThrough(new CompressionStream("gzip"));
  const compressed = await new Response(gzip).blob();
  assert.equal(await repository.writeJson(1n, compressed, slot, chunks), true);
  const stored = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
  assert.equal(await decompressArchive(stored.compressed), json);
  assert.equal(await decompressArchive(stored.receiptTail!), json);
  await repository.close();
});

test("旧快速槽迁移一次，后续日结只追加一页，缺失历史时拒绝导出残档", async () => {
  const fake = fakeFactory();
  const encode = (value: unknown) => [new TextEncoder().encode(JSON.stringify(value))];
  const old = await new Response(new Blob(encode({ 1: [1] })).stream().pipeThrough(new CompressionStream("gzip"))).blob();
  const writer = new WorkerCheckpointRepository(fake.factory, "resume", undefined, [old]);
  await writer.activate();
  for (const day of [2, 3, 4]) {
    await writer.writeJson(BigInt(day), encode({ personal_trade_confirmations: { 1: [day] } }), slot, encode({ 1: [day] }));
    const current = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
    assert.equal(Array.isArray(current.receiptPages), false);
    assert.equal([...fake.entries.values()].filter(value => value instanceof Blob).length, day - 1);
  }
  assert.deepEqual(JSON.parse(await readArchivedJson(fake.factory, "resume", 4n)).personal_trade_confirmations[1], [1, 2, 3, 4]);
  for (const [key, value] of fake.entries) if (value === old) fake.entries.delete(key);
  await assert.rejects(readArchivedJson(fake.factory, "resume", 4n), /历史页/);
  await writer.close();
});


test("完整导出合并旧交割页和新计划页，按数值顺序恢复计划，保留编号游标", async () => {
  const fake = fakeFactory();
  const encode = (value: unknown) => [new TextEncoder().encode(JSON.stringify(value))];
  const plan = (sequence: string) => ({ Investor: { plan_id: { owner: "1", sequence } } });
  const owner_sequences = [{ owner: "1", next_sequence: "11" }];
  const writer = new WorkerCheckpointRepository(fake.factory, "plans");
  await writer.activate();
  await writer.writeJson(1n, chunks, slot, encode({ 1: [1] }));
  await writer.writeJson(2n, chunks, slot, encode({ receipts: { 1: [2] }, plans: [plan("2")] }));
  await writer.writeJson(3n, encode({ personal_trade_confirmations: {}, plans: { owner_sequences, plans: [plan("10")] } }), slot);
  const full = JSON.parse(await readArchivedJson(fake.factory, "plans", 3n));
  assert.deepEqual(full.personal_trade_confirmations, { 1: [1, 2] });
  assert.deepEqual(full.plans, { owner_sequences, plans: [plan("2"), plan("10")] });
  await writer.close();
});

test("加载期间另一标签页已换局，旧游标不能重新认领写者或覆盖新局", async () => {
  const fake = fakeFactory();
  const first = new WorkerCheckpointRepository(fake.factory, "old");
  await first.activate();
  await first.writeJson(1n, chunks, slot, chunks);
  await first.writeJson(2n, chunks, slot);
  const old = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
  const second = new WorkerCheckpointRepository(fake.factory, "new");
  await second.activate();
  await second.writeJson(1n, chunks, slot);
  const stale = new WorkerCheckpointRepository(fake.factory, "stale", undefined, old.receiptPages);
  await assert.rejects(stale.activate(), /历史.*替换/);
  assert.equal(await second.writeJson(2n, chunks, slot), true);
  await Promise.all([first.close(), second.close(), stale.close()]);
});

test("读回 gzip 存档时保留底层流的异常和读取位置", async () => {
  const failure = new Error("读取历史页失败");
  const blob = new Blob(["旧存档"]);
  vi.spyOn(blob, "stream").mockImplementation(() => new ReadableStream({
    pull(controller) { controller.error(failure); },
  }));
  await assert.rejects(decompressArchive(blob), (error: Error) => {
    assert.equal(error.cause, failure);
    assert.match(error.message, /读取历史页失败/);
    assert.match(error.message, /9 字节/);
    return true;
  });
});

test("WASM 压缩的交割页和正文原样写入，归档不依赖浏览器压缩流", async () => {
  const fake = fakeFactory();
  const repo = new WorkerCheckpointRepository(fake.factory, "gzip");
  const pack = async (text: string) => new Response(new Blob([text]).stream().pipeThrough(new CompressionStream("gzip"))).blob();
  const body = await pack(json);
  const page = await pack('{"receipts":{},"plans":[]}');
  await repo.activate();
  const original = globalThis.CompressionStream;
  try {
    globalThis.CompressionStream = class { constructor() { throw new Error("本地压缩流不可用"); } } as unknown as typeof CompressionStream;
    assert.equal(await repo.writeJson(1n, body, slot, page), true);
    const stored = fake.entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
    assert.equal(await decompressArchive(stored.receiptTail!), '{"receipts":{},"plans":[]}');
    assert.equal(await decompressArchive(stored.compressed), json);
  } finally {
    globalThis.CompressionStream = original;
    await repo.close();
  }
});

test("全量初始化逐日暂存，交付前保留原快速槽及历史，交付后接续新局页序", async () => {
  const { factory, entries } = fakeFactory();
  const old = new WorkerCheckpointRepository(factory, "old");
  await old.activate();
  await old.writeJson(1n, chunks, slot, new Blob(["旧页"]));
  await old.writeJson(2n, chunks, slot);
  await old.close();
  const previous = entries.get(QUICK_SAVE_KEY);
  const writer = new WorkerCheckpointRepository(factory, "new");
  await writer.activate();
  await beginInitialization(factory, "new");
  await writer.writeJson(10n, chunks, slot, new Blob(["第一页"]));
  await writer.writeJson(20n, chunks, slot, new Blob(["第二页"]));
  assert.equal(entries.get(QUICK_SAVE_KEY), previous);
  assert.ok(entries.has(QUICK_SAVE_KEY + ":history:old:0"));
  await assert.rejects(commitInitialization(factory, "new", 10n), /序号|租约/);
  assert.equal(entries.get(QUICK_SAVE_KEY), previous);
  await commitInitialization(factory, "new", 20n);
  assert.equal(entries.has(QUICK_SAVE_KEY + ":history:old:0"), false);
  assert.deepEqual((entries.get(QUICK_SAVE_KEY) as PackedQuickStart).receiptPages, { series: "new", length: 1 });
  assert.equal(await (entries.get(QUICK_SAVE_KEY + ":history:new:0") as Blob).text(), "第一页");
  await writer.writeJson(30n, chunks, slot);
  assert.equal(await (entries.get(QUICK_SAVE_KEY + ":history:new:1") as Blob).text(), "第二页");
  await writer.close();
  assert.equal((entries.get(QUICK_SAVE_KEY) as { seq: string }).seq, "30");
});

test("取消或写入失败后释放暂存页，原快速槽仍可读", async () => {
  const { factory, entries } = fakeFactory();
  entries.set(QUICK_SAVE_KEY, "旧局");
  let fail = false;
  const writer = new WorkerCheckpointRepository(factory, "new", async () => {
    if (fail) throw new Error("模拟写入失败");
  });
  await writer.activate();
  await beginInitialization(factory, "new");
  await assert.rejects(commitInitialization(factory, "new", 0n), /序号|租约/);
  await writer.writeJson(10n, chunks, slot, new Blob(["暂存"]));
  await writer.writeJson(20n, chunks, slot);
  fail = true;
  await assert.rejects(writer.writeJson(30n, chunks, slot), /模拟写入失败/);
  await writer.close();
  assert.equal(entries.get(QUICK_SAVE_KEY), "旧局");
  assert.equal(entries.has(QUICK_SAVE_KEY + ":history:new:0"), false);
  await assert.rejects(commitInitialization(factory, "new", 20n), /序号|租约/);
});

test("另一局接管写入租约后不能提交过期预演或清除新局", async () => {
  const { factory, entries } = fakeFactory();
  const writer = new WorkerCheckpointRepository(factory, "new");
  await writer.activate();
  await beginInitialization(factory, "new");
  await writer.writeJson(10n, chunks, slot);
  const other = new WorkerCheckpointRepository(factory, "other");
  await other.activate();
  await other.writeJson(1n, chunks, slot);
  await assert.rejects(commitInitialization(factory, "new", 10n), /租约/);
  await writer.close();
  assert.equal((entries.get(QUICK_SAVE_KEY) as { lease: string }).lease, "other");
  await other.close();
});

test("空库开始预演后删除快速槽，首份日结不能误认成普通新局重新覆盖", async () => {
  const { factory, entries } = fakeFactory();
  let created = false;
  const open = factory.open.bind(factory);
  factory.databases = async () => created ? [{ name: SAVE_DATABASE, version: 1 }] : [];
  factory.open = (...args) => { created = true; return open(...args); };
  const writer = new WorkerCheckpointRepository(factory, "new");
  await writer.activate();
  await beginInitialization(factory, "new");
  entries.clear();
  assert.equal(await writer.writeJson(10n, chunks, slot), false);
  assert.equal(entries.has(QUICK_SAVE_KEY), false);
  await writer.close();
});

for (const next of ["继续旧局", "另开预演"]) {
  test(`多日预演异常中断，${next}接管时原子回收暂存页且保留正式历史`, async () => {
    const { factory, entries } = fakeFactory();
    const old = new WorkerCheckpointRepository(factory, "old");
    await old.activate();
    await old.writeJson(1n, chunks, slot, new Blob(["正式页"]));
    await old.writeJson(2n, chunks, slot);
    await old.close();
    const published = entries.get(QUICK_SAVE_KEY) as PackedQuickStart;
    const staged = new WorkerCheckpointRepository(factory, "stage");
    await staged.activate();
    await beginInitialization(factory, "stage");
    for (const day of [1n, 2n, 3n]) await staged.writeJson(day, chunks, slot, new Blob(["暂存"]));
    const stagedKeys = () => [...entries.keys()].filter(key => key.startsWith(QUICK_SAVE_KEY + ":history:stage:"));
    assert.equal(stagedKeys().length, 2);

    const replacement = new WorkerCheckpointRepository(factory, "next", undefined,
      next === "继续旧局" ? published.receiptPages : []);
    await replacement.activate();
    assert.deepEqual(stagedKeys(), []);
    assert.equal(entries.get(QUICK_SAVE_KEY), published);
    if (next === "另开预演") await beginInitialization(factory, "next");
    assert.equal(await replacement.writeJson(4n, chunks, slot), true);
    assert.equal(await staged.writeJson(5n, chunks, slot), false);
    await staged.close();
    await replacement.close();
    assert.equal(await (entries.get(QUICK_SAVE_KEY + ":history:old:0") as Blob).text(), "正式页");
    if (next === "另开预演") assert.equal(entries.get(QUICK_SAVE_KEY), published);
    else assert.equal((entries.get(QUICK_SAVE_KEY) as { lease: string }).lease, "next");
  });
}

test("已认领的租约在预演前被手动存档撤销后，不能当成空库重新认领", async () => {
  const { factory, entries } = fakeFactory();
  const writer = new WorkerCheckpointRepository(factory, "stage");
  await writer.activate();
  entries.delete(QUICK_SAVE_KEY + ":writer");
  entries.set(QUICK_SAVE_KEY, "另一标签页手动导入的档");
  await assert.rejects(beginInitialization(factory, "stage"), /租约/);
  assert.equal(entries.has(QUICK_SAVE_KEY + ":writer"), false);
  assert.equal(entries.get(QUICK_SAVE_KEY), "另一标签页手动导入的档");
  await writer.close();
});
