import assert from "node:assert/strict";
import { test } from "vitest";
import { publicReportGold } from "../components/company/public-report-fixture.ts";
import { companyIdOf } from "../config/company-ids.ts";
import {
  normalizePublicReportById,
  normalizePublicReportPage,
  normalizeSerdeMaps,
  prepareSaveForWasm,
} from "./serde-normalize.ts";
import { defaultCatalogFixture } from "./catalog-test-fixture.ts";
import { parseProtocolSnapshot } from "./protocol/parse.ts";
import { reduceEngineUpdate } from "./protocol/reduce.ts";
import { createProtocolState } from "./protocol/types.ts";
import {
  FIXTURE_STOCK_CODE,
  FIXTURE_STOCK_ID,
  frame,
  snapshot as fixtureSnapshot,
  tickBatch,
} from "./protocol-test-fixtures.ts";

const financials = publicReportGold().financials;
Object.assign(financials, { version_kind: "Original", version_supersedes: null });
Object.assign(financials.balance_sheet, { total_assets: "9007199254740993.01", total_liabilities: "0.00", total_equity: "9007199254740993.01", closing_cash: "1.00" });
Object.assign(financials.income.quarter, { net_income: "1.00" });
Object.assign(financials.income.report_period, { net_income: "1.00" });
Object.assign(financials.income.cumulative, { net_income: "1.00", income_tax: "0.00" });
Object.assign(financials.cash_flow, { operating: "1.00", investing: "0.00", financing: "0.00", net_change: "1.00" });

const publicReport = {
  id: "9007199254740993",
  // wire 的 company_id 是数值 CompanyId（u32，ADR 0041）；十进制串 id 仍按不透明文本保留。
  company_id: companyIdOf("C-600101"),
  source: "SimpleGenerated",
  period: "2030-03-31",
  kind: "Quarter",
  version_sequence: "9007199254740993",
  supersedes: null,
  approved_date: "2030-04-01",
  approved_second_of_day: 64_800,
  published_date: "2030-04-02",
  published_second_of_day: 64_800,
  financials,
  accounting: {
    total_assets: "9007199254740993.01",
    total_liabilities: "0.00",
    total_equity: "9007199254740993.01",
    closing_cash: "1.00",
    quarter_net_income: "1.00",
    net_income: "1.00",
    report_period_net_income: "1.00",
    income_tax: "0.00",
    operating_cash_flow: "1.00",
    investing_cash_flow: "0.00",
    financing_cash_flow: "0.00",
    net_cash_change: "1.00",
    prior_year_net_income: { Unavailable: { reason: "NoPriorYearHistory" } },
  },
};

test("WASM save normalization preserves nested Rust maps as JSON objects", () => {
  const raw = new Map<unknown, unknown>([
    ["snapshot", new Map([
      ["markets", new Map<unknown, unknown>([["0", new Map([["last_price", "1000"]])]])],
      ["accounts", new Map<unknown, unknown>([[0, new Map([["cash", "100000"]])]])],
    ])],
    ["resting_orders", new Map<unknown, unknown>([["0", []]])],
    ["price_history", new Map<unknown, unknown>([["0", ["1000", "1001"]]])],
    ["market_minute_closes", new Map<unknown, unknown>([["0", [
      { absolute_trading_minute: 0, close: "1001" },
    ]]])],
  ]);

  const normalized = normalizeSerdeMaps<Record<string, unknown>>(raw);

  assert.deepEqual(JSON.parse(JSON.stringify(normalized)), {
    snapshot: {
      markets: { "0": { last_price: "1000" } },
      accounts: { "0": { cash: "100000" } },
    },
    resting_orders: { "0": [] },
    price_history: { "0": ["1000", "1001"] },
    market_minute_closes: {
      "0": [{ absolute_trading_minute: 0, close: "1001" }],
    },
  });
  assert.doesNotThrow(() => JSON.stringify(normalized));
});

test("WASM normalization creates null-prototype objects for maps and plain records", () => {
  const normalized = normalizeSerdeMaps<Record<string, unknown>>({
    map: new Map([["nested", { value: 1 }]]),
    record: { value: 2 },
  });

  assert.equal(Object.getPrototypeOf(normalized), null);
  assert.equal(Object.getPrototypeOf(normalized.map), null);
  assert.equal(Object.getPrototypeOf((normalized.map as { nested: object }).nested), null);
  assert.equal(Object.getPrototypeOf(normalized.record), null);
});

test("WASM normalization preserves dangerous keys as own data properties", () => {
  const normalized = normalizeSerdeMaps<Record<string, unknown>>(JSON.parse(
    '{"__proto__":{"polluted":true},"constructor":1,"prototype":2}',
  ));

  assert.equal(Object.getPrototypeOf(normalized), null);
  assert.equal(Object.hasOwn(normalized, "__proto__"), true);
  assert.deepEqual(normalized.__proto__, Object.assign(Object.create(null), { polluted: true }));
  assert.equal(normalized.constructor, 1);
  assert.equal(normalized.prototype, 2);
  assert.equal(({} as { polluted?: boolean }).polluted, undefined);
});

test("WASM normalization rejects duplicate keys after stringification", () => {
  assert.throws(
    () => normalizeSerdeMaps(new Map<unknown, unknown>([[1, "number"], ["1", "string"]])),
    /重复/,
  );
});

test("WASM save normalization preserves Money strings and converts safe bigint integers", () => {
  const normalized = normalizeSerdeMaps<Record<string, unknown>>({
    snapshot: { seq: 3_680n, markets: new Map([["300260", { best_bid: "3680" }]]) },
  });

  assert.deepEqual(JSON.parse(JSON.stringify(normalized)), {
    snapshot: { seq: 3_680, markets: { "300260": { best_bid: "3680" } } },
  });
});

test("WASM save normalization preserves absent optional market values for strict boundary rejection", () => {
  const normalized = normalizeSerdeMaps<Record<string, unknown>>({
    snapshot: { markets: new Map([["300260", { best_bid: undefined }]]) },
  });

  const snapshot = normalized.snapshot as { markets: Record<string, { best_bid?: string }> };
  assert.equal(Object.getPrototypeOf(snapshot), null);
  assert.equal(Object.getPrototypeOf(snapshot.markets), null);
  assert.equal(Object.getPrototypeOf(snapshot.markets["300260"]), null);
  assert.equal(snapshot.markets["300260"]?.best_bid, undefined);
  assert.equal(Object.hasOwn(snapshot.markets["300260"]!, "best_bid"), true);
});

test("WASM public report parser preserves opaque IDs and decimal strings", () => {
  const page = normalizePublicReportPage(new Map<string, unknown>([
    ["reports", [new Map(Object.entries(publicReport))]],
    ["next_cursor", publicReport.id],
  ]));

  assert.equal(page.reports[0]?.id, "9007199254740993");
  assert.equal(page.reports[0]?.version_sequence, "9007199254740993");
  assert.equal(page.reports[0]?.accounting.total_assets, "9007199254740993.01");
  assert.equal(page.next_cursor, "9007199254740993");
});

test("WASM public report parser rejects malformed worker payloads", () => {
  assert.throws(
    () => normalizePublicReportById({ ...publicReport, accounting: { ...publicReport.accounting, total_assets: 1 } }),
    /精确十进制字符串/,
  );
});

test("WASM public report parser rejects malformed opaque IDs and fixed-point decimals", () => {
  assert.throws(
    () => normalizePublicReportById({ ...publicReport, id: "1e3" }),
    /无损非负十进制字符串/,
  );
  assert.throws(
    () => normalizePublicReportById({ ...publicReport, accounting: { ...publicReport.accounting, total_assets: "1.2" } }),
    /精确十进制字符串/,
  );
});

test("WASM restore converts validated numeric account IDs back to numeric Map keys", () => {
  const slot = {
    snapshot: {
      accounts: {
        "0": { cash: "100000", positions: {} },
        "12": { cash: "200000", positions: {} },
      },
    },
    retail_experience: {
      "12": { stocks: {} },
    },
    npc_attention: {},
    runtime_state: {
      poisoned: false,
      next_receipt_base: "0",
      live_envelopes: [],
      retail_projection_seen: [],
      strategy_states: {
        "12": { Institution: { style: "Balanced" } },
      },
    },
    information_states: {},
    belief_books: {},
    watchlists: {},
    price_memories: {},
    plans: { plans: [] },
  };

  const prepared = prepareSaveForWasm(slot as unknown as {
    snapshot: { accounts: Record<string, unknown> };
    retail_experience: Record<string, unknown>;
    npc_attention: Record<string, unknown>;
    runtime_state: { strategy_states: Record<string, unknown> };
    information_states: Record<string, unknown>;
    belief_books: Record<string, unknown>;
    watchlists: Record<string, unknown>;
    price_memories: Record<string, unknown>;
    plans: { plans: readonly unknown[] };
  }) as {
    snapshot: { accounts: Map<number, unknown> };
    retail_experience: Map<number, unknown>;
    runtime_state: { strategy_states: Map<number, unknown> };
  };

  assert.ok(prepared.snapshot.accounts instanceof Map);
  assert.deepEqual([...prepared.snapshot.accounts.keys()], [0, 12]);
  assert.ok(prepared.retail_experience instanceof Map);
  assert.deepEqual([...prepared.retail_experience.keys()], [12]);
  assert.ok(prepared.runtime_state.strategy_states instanceof Map);
  assert.deepEqual([...prepared.runtime_state.strategy_states.keys()], [12]);
});

test("WASM restore rehydrates every new-save account map without changing decimal map keys", () => {
  const slot = {
    snapshot: { accounts: { "0": {} } },
    npc_attention: { "1": {} },
    runtime_state: {
      poisoned: false,
      next_receipt_base: "3",
      live_envelopes: [{ key: "preserved" }],
      retail_projection_seen: [{ index: "2" }],
      strategy_states: { "1": {} },
    },
    retail_experience: { "1": {} },
    information_states: { "1": {} },
    belief_books: { "1": {} },
    watchlists: { "1": {} },
    price_memories: { "1": {} },
    plans: { plans: [{ Investor: { plan_id: { owner: "2", sequence: "0" } } }] },
  };

  const prepared = prepareSaveForWasm(slot as never) as Record<string, unknown>;

  for (const field of [
    "snapshot", "npc_attention", "runtime_state.strategy_states", "retail_experience",
    "information_states", "belief_books", "watchlists", "price_memories",
  ]) {
    const value = field === "snapshot"
      ? (prepared.snapshot as { accounts: unknown }).accounts
      : field === "runtime_state.strategy_states"
        ? ((prepared.runtime_state as { strategy_states: unknown }).strategy_states)
      : prepared[field];
    assert.ok(value instanceof Map, `${field} must cross the WASM boundary as a Map`);
  }
  assert.deepEqual((prepared.plans as { plans: unknown }).plans, slot.plans.plans);
  assert.ok(Array.isArray((prepared.plans as { plans: unknown }).plans));
  assert.deepEqual(
    prepared.runtime_state,
    {
      poisoned: false,
      next_receipt_base: "3",
      live_envelopes: [{ key: "preserved" }],
      retail_projection_seen: [{ index: "2" }],
      strategy_states: new Map([[1, {}]]),
    },
    "non-map runtime_state authority must cross the WASM boundary unchanged",
  );
});

test("WASM restore rejects malformed account-map keys", () => {
  assert.throws(
    () => prepareSaveForWasm({ snapshot: { accounts: { "1e3": {} } } } as never),
    /账户 ID/,
  );
  assert.throws(
    () => prepareSaveForWasm({
      snapshot: { accounts: {} },
      runtime_state: { strategy_states: { "9007199254740992": {} } },
    } as never),
    /策略状态账户 ID 超出 JavaScript 安全整数范围/,
  );
  assert.throws(
    () => prepareSaveForWasm({
      snapshot: { accounts: { "01": {} } },
    } as never),
    /账户 ID 不是规范非负十进制整数：01/,
  );
  assert.throws(
    () => prepareSaveForWasm({
      snapshot: { accounts: { "1": {}, "01": {} } },
    } as never),
    /账户 ID 转换后重复：01/,
  );
});

test("WASM normalization aligns u64/i64 safe boundary and Option::None null with protocol contract", () => {
  const maxSafe = 9_007_199_254_740_991n;
  const normalized = normalizeSerdeMaps<{
    u64_safe: number;
    i64_safe_neg: number;
    option_none: null;
  }>(Object.assign(Object.create(null), {
    u64_safe: maxSafe,
    i64_safe_neg: -maxSafe,
    option_none: null,
  }));

  assert.equal(typeof normalized.u64_safe, "number");
  assert.equal(normalized.u64_safe, 9_007_199_254_740_991);
  assert.equal(typeof normalized.i64_safe_neg, "number");
  assert.equal(normalized.i64_safe_neg, -9_007_199_254_740_991);
  assert.equal(normalized.option_none, null);

  for (const unsafe of [9_007_199_254_740_992n, -9_007_199_254_740_992n]) {
    assert.throws(() => normalizeSerdeMaps(unsafe), /安全整数范围/);
  }
});

test("Real Snapshot, TickBatch, and SaveSlot after to_js normalization match frontend consumption", () => {
  const plainNullProto = <T>(obj: T): T => {
    if (Array.isArray(obj)) return obj.map(plainNullProto) as T;
    if (obj !== null && typeof obj === "object") {
      const out = Object.create(null) as Record<string, unknown>;
      for (const [k, v] of Object.entries(obj)) out[k] = plainNullProto(v);
      return out as T;
    }
    return obj;
  };

  // 1. Snapshot: 模拟 to_js 输出（null-prototype 对象 + Option::None 为 null + 安全 bigint）
  const rawSnap = plainNullProto({
    ...fixtureSnapshot(0, 0),
    tick: 0n,
    seq: 0n,
  });
  const normalizedSnap = normalizeSerdeMaps(rawSnap);
  const parsedSnap = parseProtocolSnapshot(normalizedSnap, "test.to_js.snapshot", defaultCatalogFixture);
  const expectedSnap = parseProtocolSnapshot(fixtureSnapshot(0, 0), "test.expected.snapshot", defaultCatalogFixture);
  assert.deepEqual(parsedSnap, expectedSnap);

  // 2. TickBatch: 模拟 to_js 输出进入 reduceEngineUpdate
  const state0 = createProtocolState(parsedSnap, "gen-1", defaultCatalogFixture);
  const rawBatch = plainNullProto({
    TickBatch: {
      ...tickBatch([frame(1, 0, [FIXTURE_STOCK_ID])], fixtureSnapshot(1, 1)).TickBatch,
      frames: [{
        ...frame(1, 0, [FIXTURE_STOCK_ID]),
        tick: 1n,
        seq_from: 0n,
        seq_to: 1n,
      }],
    },
  });
  const normalizedBatch = normalizeSerdeMaps(rawBatch);
  const actualReduction = reduceEngineUpdate(state0, "gen-1", normalizedBatch);
  const expectedReduction = reduceEngineUpdate(
    state0,
    "gen-1",
    tickBatch([frame(1, 0, [FIXTURE_STOCK_ID])], fixtureSnapshot(1, 1)),
  );
  assert.equal(actualReduction.kind, "applied");
  assert.equal(expectedReduction.kind, "applied");
  assert.deepEqual(actualReduction.state.snapshot, expectedReduction.state.snapshot);
  assert.deepEqual(actualReduction.state.cursor, expectedReduction.state.cursor);
  assert.deepEqual(actualReduction.state.snapshot.markets[FIXTURE_STOCK_CODE], expectedReduction.state.snapshot.markets[FIXTURE_STOCK_CODE]);

  // 3. SaveSlot: 模拟 to_js 输出经 normalizeSerdeMaps 后再经 prepareSaveForWasm 恢复 Map 边界
  const rawSaveSlot = plainNullProto({
    snapshot: fixtureSnapshot(1, 1),
    npc_attention: { "0": {} },
    runtime_state: {
      poisoned: false,
      next_receipt_base: "1",
      live_envelopes: [],
      retail_projection_seen: [],
      strategy_states: { "0": { Institution: { style: "Balanced" } } },
    },
    retail_experience: { "0": { stocks: {} } },
    information_states: { "0": {} },
    belief_books: { "0": {} },
    watchlists: { "0": {} },
    price_memories: { "0": {} },
    plans: { plans: [] },
  });
  const normalizedSave = normalizeSerdeMaps<Parameters<typeof prepareSaveForWasm>[0]>(rawSaveSlot);
  const prepared = prepareSaveForWasm(normalizedSave) as {
    snapshot: { tick: number; seq: number; accounts: Map<number, unknown> };
    runtime_state: { strategy_states: Map<number, unknown> };
    retail_experience: Map<number, unknown>;
  };
  assert.equal(prepared.snapshot.tick, 1);
  assert.equal(prepared.snapshot.seq, 1);
  assert.ok(prepared.snapshot.accounts instanceof Map);
  assert.ok(prepared.runtime_state.strategy_states instanceof Map);
  assert.ok(prepared.retail_experience instanceof Map);
});
