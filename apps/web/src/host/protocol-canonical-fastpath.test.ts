import assert from "node:assert/strict";
import { test } from "vitest";
import { canonicalJson } from "./protocol/canonical.ts";
import { isRecord } from "./protocol/guards.ts";
import { ProtocolError } from "./protocol/types.ts";

// 冻结 b8813277 的 stableValue 作为差分参考，避免优化与测试共享实现。
function referenceStableValue(value: unknown): string {
  switch (typeof value) {
    case "string":
      return JSON.stringify(value);
    case "number":
      if (!Number.isFinite(value)) return referenceUnsupported(value);
      return JSON.stringify(value);
    case "boolean":
      return JSON.stringify(value);
    case "object":
      if (value === null) return "null";
      if (Array.isArray(value)) return `[${value.map(referenceStableValue).join(",")}]`;
      if (isRecord(value)) {
        return `{${Object.keys(value)
          .sort()
          .map((key) => `${JSON.stringify(key)}:${referenceStableValue(value[key])}`)
          .join(",")}}`;
      }
      return referenceUnsupported(value);
    default:
      return referenceUnsupported(value);
  }
}

function referenceUnsupported(value: unknown): never {
  throw new ProtocolError(
    "PROTOCOL_MALFORMED",
    "protocol.canonical",
    `协议包含不支持的值：${typeof value}`,
  );
}

type Outcome =
  | { readonly ok: true; readonly value: string }
  | { readonly ok: false; readonly name: string; readonly code: string; readonly where: string; readonly message: string };

function outcome(run: () => string): Outcome {
  try {
    return { ok: true, value: run() };
  } catch (error) {
    assert.ok(error instanceof ProtocolError);
    return { ok: false, name: error.name, code: error.code, where: error.where, message: error.message };
  }
}

function assertDifferential(factory: () => unknown): void {
  assert.deepEqual(outcome(() => canonicalJson(factory())), outcome(() => referenceStableValue(factory())));
}

test("stableValue 差分保留字符串转义、孤立 surrogate 与原始字节", () => {
  for (const value of ["", "plain", "quote\"\\\n\r\t\b\f", "控制\u0000\u001f", "中文😀", "\ud800", "\udfff", "a\ud800b\udfffc", "</script>"]) {
    assertDifferential(() => value);
  }
});

test("stableValue 差分保留 number、-0 与指数格式", () => {
  for (const value of [0, -0, 1, -1, 0.1, 1e-7, 1e-6, 1e20, 1e21, 1.2345678901234567, Number.MAX_VALUE, Number.MIN_VALUE, Number.MAX_SAFE_INTEGER]) {
    assertDifferential(() => value);
  }
  assert.equal(canonicalJson(-0), "0");
  assert.equal(canonicalJson(1e-7), "1e-7");
  assert.equal(canonicalJson(1e21), "1e+21");
});

test("stableValue 差分保留 boolean、null 与稀疏数组 species 语义", () => {
  for (const value of [true, false, null]) assertDifferential(() => value);
  const sparse = [1];
  sparse.length = 4;
  sparse[2] = 3;
  assertDifferential(() => sparse);
  assert.equal(canonicalJson(sparse), "[1,,3,]");
  class SparseArray extends Array<unknown> {
    static get [Symbol.species]() { return Array; }
  }
  const speciesSparse = new SparseArray(4);
  speciesSparse[0] = "first";
  speciesSparse[3] = "last";
  assertDifferential(() => speciesSparse);
});

test("stableValue 差分保留额外 enumerable key、形状不符与 getter 读取顺序", () => {
  const canonicalOrder = ["entity", "local_event_index", "phase_rank", "source"] as const;
  function withGetters(keys: readonly string[], extra?: readonly [string, unknown]): { value: Record<string, unknown>; reads: string[] } {
    const reads: string[] = [];
    const values: Record<string, unknown> = {
      entity: { Stock: "000812" },
      local_event_index: 7,
      phase_rank: 4,
      source: "Sealed",
      ...(extra === undefined ? {} : { [extra[0]]: extra[1] }),
    };
    const value: Record<string, unknown> = {};
    for (const key of keys) {
      Object.defineProperty(value, key, {
        enumerable: true,
        configurable: true,
        get() { reads.push(key); return values[key]; },
      });
    }
    return { value, reads };
  }
  function observe(serialize: (value: unknown) => string, keys: readonly string[], extra?: readonly [string, unknown]) {
    const input = withGetters(keys, extra);
    const result = outcome(() => serialize(input.value));
    return { result, reads: input.reads };
  }
  for (const keys of [
    canonicalOrder,
    [...canonicalOrder].reverse(),
    ["source", "phase_rank", "entity", "local_event_index"],
  ]) {
    assert.deepEqual(observe(canonicalJson, keys), observe(referenceStableValue, keys));
  }
  for (const [extraKey, extraValue] of [["aaa", 1], ["zzz", 2]] as const) {
    const keys = [extraKey, ...canonicalOrder];
    const input = withGetters(keys, [extraKey, extraValue]);
    const descriptor = Object.getOwnPropertyDescriptor(input.value, extraKey);
    assert.equal(Object.hasOwn(input.value, extraKey), true);
    assert.equal(descriptor?.enumerable, true);
    assert.deepEqual(Object.keys(input.value), keys);
    const canonical = observe(canonicalJson, keys, [extraKey, extraValue]);
    const reference = observe(referenceStableValue, keys, [extraKey, extraValue]);
    assert.deepEqual(canonical, reference);
    assert.equal(canonical.result.ok, true);
    assert.equal(reference.result.ok, true);
    if (canonical.result.ok && reference.result.ok) {
      assert.equal(canonical.result.value, reference.result.value);
    }
  }
  const missing = ["entity", "local_event_index", "source"];
  assert.deepEqual(observe(canonicalJson, missing), observe(referenceStableValue, missing));

  for (const entity of [{ Stock: "000812" }, { Account: "0" }]) {
    const reads: string[] = [];
    const value = Object.defineProperty({}, Object.keys(entity)[0]!, {
      enumerable: true,
      get() { reads.push(Object.keys(entity)[0]!); return Object.values(entity)[0]; },
    });
    assert.equal(canonicalJson(value), referenceStableValue(value));
    assert.equal(reads.length, 2);
  }
});

test("stableValue 差分保留非法值的完整错误三元组", () => {
  for (const factory of [
    () => undefined,
    () => Symbol("invalid"),
    () => 1n,
    () => () => undefined,
    () => Number.NaN,
    () => Number.POSITIVE_INFINITY,
    () => Number.NEGATIVE_INFINITY,
    () => ({ valid: 1, invalid: undefined }),
    () => [1, Number.NaN, 3],
    () => ({ key: { entity: { Stock: Symbol("invalid") }, local_event_index: 0, phase_rank: 4, source: "Sealed" } }),
  ]) {
    assertDifferential(factory);
  }
  const error = outcome(() => canonicalJson(undefined));
  assert.deepEqual(error, {
    ok: false,
    name: "ProtocolError",
    code: "PROTOCOL_MALFORMED",
    where: "protocol.canonical",
    message: "协议包含不支持的值：undefined",
  });
});

test("stableValue 差分覆盖嵌套 fact、稳定键变体与属性插入顺序", () => {
  const facts = [
    { key: { source: "Sealed", phase_rank: 4, local_event_index: 0, entity: { Stock: "000812" } }, event: { Trade: { seq: 1, code: "000812", price: "1000", qty: 100, maker: "0", taker: "1" } } },
    { event: { IntentRejected: { seq: 2, account: "0", code: "000812", reason: "UnknownStock" } }, key: { local_event_index: 1, entity: { Account: "0" }, source: "Sealed", phase_rank: 4 } },
    { key: { local_event_index: 2, source: "DayEnd", entity: "Session", phase_rank: 5 }, event: { DayBoundary: { seq: 3, day: 1, closed_daily_candles: {} } } },
  ];
  for (const fact of facts) assertDifferential(() => fact);
  assertDifferential(() => ({ TickBatch: { frames: [{ tick: 1, facts, seq_from: 0, seq_to: 3 }], runtime_snapshot: null } }));

  const keys = ["entity", "local_event_index", "phase_rank", "source"] as const;
  function permutations<T>(items: readonly T[]): T[][] {
    if (items.length === 0) return [[]];
    return items.flatMap((item, index) => permutations([...items.slice(0, index), ...items.slice(index + 1)]).map((rest) => [item, ...rest]));
  }
  for (const order of permutations(keys)) {
    const key: Record<string, unknown> = {};
    const values = { entity: { Account: "0" }, local_event_index: 9, phase_rank: 4, source: "Sealed" } as const;
    for (const name of order) key[name] = values[name];
    assert.equal(canonicalJson(key), referenceStableValue(key));
  }
});
