import assert from "node:assert/strict"
import { test } from "vitest";
import { gzipSaveCodec } from "../host/gzip-save-codec.ts"
import { CompressedLocalStorageSaveRepository, CompressedSaveRepository } from "./save-repository.ts"
import { parseSaveSlot } from "./save-schema.ts"
import { currentSaveFixture } from "./current-save-fixture.ts"

const mature = parseSaveSlot(currentSaveFixture())

test("browser save rejects an old generation after asynchronous compression", async () => {
  let stored = "previous valid save";
  let current = true;
  let release: (value: string) => void = () => { throw new Error("missing codec release"); };
  const compressed = new Promise<string>((resolve) => { release = resolve; });
  const repository = new CompressedLocalStorageSaveRepository({
    getItem: () => stored,
    setItem: (_key, value) => { stored = value; },
  }, { encode: async () => compressed, decode: async (text) => text }, "save");
  const pending = repository.save(mature, () => current);
  current = false;
  release("new save");
  await pending;
  assert.equal(stored, "previous valid save");
});

test("compressed browser save repository preserves the current authority state", async () => {
  let stored: string | null = null
  const codec = {
    encode: async (text: string) => `encoded:${text}`,
    decode: async (text: string) => text.slice("encoded:".length),
  }
  const repository = new CompressedLocalStorageSaveRepository({
    getItem: () => stored,
    setItem: (_key, value) => { stored = value },
  }, codec, "save")

  await repository.save(mature)
  assert.equal(typeof stored, "string")
  assert.ok((stored ?? "").startsWith("gzip:"))
  assert.deepEqual(await repository.load(), mature)
})

test("公共 save 在编码前拒绝非法输入并保留错误文案", async () => {
  let encodes = 0;
  const repository = new CompressedLocalStorageSaveRepository({
    getItem: () => null,
    setItem: () => { throw new Error("非法输入不得写入"); },
  }, { encode: async (text) => { encodes += 1; return text }, decode: async (text) => text })
  await assert.rejects(repository.save({ ...mature, schema_version: 1 }), /写入浏览器存档失败.*schema_version/)
  assert.equal(encodes, 0)
})

test("saveParsed 与公共 save 生成完全相同的 gzip 字节", async () => {
  const write = async (parsed: boolean) => {
    let stored: string | null = null;
    const repository = new CompressedLocalStorageSaveRepository({
      getItem: () => stored,
      setItem: (_key, value) => { stored = value },
    }, gzipSaveCodec)
    if (parsed) await repository.saveParsed(mature)
    else await repository.save(currentSaveFixture())
    return stored;
  };
  const oldBytes = await write(false);
  const newBytes = await write(true);
  assert.equal(newBytes, oldBytes);
  assert.deepEqual(await new CompressedLocalStorageSaveRepository({
    getItem: () => newBytes,
    setItem: () => undefined,
  }, gzipSaveCodec).load(), mature)
})

test("saveParsed 的 isCurrent=false 不写入，编码和存储错误保持原文案", async () => {
  let stores = 0;
  const repository = new CompressedSaveRepository({
    getItem: () => null,
    setItem: () => { stores += 1; return true },
  }, gzipSaveCodec)
  assert.equal(await repository.saveParsed(mature, () => false), false);
  assert.equal(stores, 0)
  const encodeFailure = new CompressedSaveRepository({ getItem: () => null, setItem: () => true }, {
    encode: async () => { throw new Error("encode unavailable") }, decode: async (text) => text,
  })
  await assert.rejects(encodeFailure.saveParsed(mature), /写入浏览器存档失败：encode unavailable/)
  const storageFailure = new CompressedSaveRepository({ getItem: () => null, setItem: () => { throw new Error("storage unavailable") } }, gzipSaveCodec)
  await assert.rejects(storageFailure.saveParsed(mature), /写入浏览器存档失败：storage unavailable/)
})

test("compressed browser save repository rejects unwrapped local data", async () => {
  const repository = new CompressedLocalStorageSaveRepository({
    getItem: () => JSON.stringify(mature),
    setItem: () => undefined,
  }, gzipSaveCodec)
  await assert.rejects(repository.load(), /gzip:/)
})

test("compressed browser save repository reports malformed JSON and rejects old schema", async () => {
  let stored = "gzip:{"
  const repository = new CompressedLocalStorageSaveRepository({
    getItem: () => stored,
    setItem: () => undefined,
  }, { encode: async (text) => text, decode: async (text) => text }, "save")
  await assert.rejects(repository.load(), /存档不是合法 JSON/)
  stored = `gzip:${JSON.stringify({ ...mature, schema_version: 1 })}`
  await assert.rejects(repository.load(), /schema_version/)
  stored = `gzip:${JSON.stringify({ ...mature, seed: Number.MAX_SAFE_INTEGER + 1 })}`
  await assert.rejects(repository.load(), /seed/)
  const candle = mature.snapshot.daily_candles["0"]?.[0]
  if (candle === undefined) throw new Error("current save fixture must contain a daily candle")
  const daily_candles = { ...mature.snapshot.daily_candles, "0": [{ ...candle, trade_stats: { turnover_cents: 42, trade_count: 1 } }] }
  stored = `gzip:${JSON.stringify({ ...mature, snapshot: { ...mature.snapshot, daily_candles } })}`
  await assert.rejects(repository.load(), /turnover_cents/)
})

test("compressed browser save repository reports storage and decoding failures", async () => {
  const writeFailure = new CompressedLocalStorageSaveRepository({
    getItem: () => null,
    setItem: () => { throw new Error("quota exhausted") },
  }, { encode: async (text) => text, decode: async (text) => text }, "save")
  await assert.rejects(writeFailure.save(mature), /写入浏览器存档失败.*quota exhausted/)

  const readFailure = new CompressedLocalStorageSaveRepository({
    getItem: () => { throw new Error("storage unavailable") },
    setItem: () => undefined,
  }, gzipSaveCodec)
  await assert.rejects(readFailure.load(), /读取浏览器存档失败.*storage unavailable/)

  const decodeFailure = new CompressedLocalStorageSaveRepository({
    getItem: () => "gzip:broken",
    setItem: () => undefined,
  }, { encode: async (text) => text, decode: async () => { throw new Error("bad gzip") } }, "save")
  await assert.rejects(decodeFailure.load(), /解压浏览器存档失败.*bad gzip/)
})

test("gzip 跨块解压保留中文和换行，损坏的数据明确报错", async () => {
  const text = "玩家进度 📈\n".repeat(10000);
  const encoded = await gzipSaveCodec.encode(text);
  assert.equal(await gzipSaveCodec.decode(encoded), text);
  await assert.rejects(gzipSaveCodec.decode(encoded.slice(0, -12)));
});
