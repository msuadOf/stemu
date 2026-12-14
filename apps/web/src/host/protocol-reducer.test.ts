import assert from "node:assert/strict";
import { test } from "vitest";
import { reduceEngineUpdate } from "./protocol/reduce.ts";
import { normalizeEngineUpdate } from "./protocol/normalize.ts";
import { parseEngineUpdate } from "./protocol/parse.ts";
import { translateEngineUpdate } from "./protocol/stock-identity.ts";
import {
  baseState,
  civilUpdate,
  firstFrame,
  frame,
  isJsonRecord,
  recordArray,
  snapshot,
  tickBatch,
} from "./protocol-test-fixtures.ts";
import type { JsonRecord, JsonValue } from "./protocol-test-fixtures.ts";
import type { CatalogResolver } from "./catalog-resolver.ts";
import type { ProtocolState } from "./protocol/types.ts";
import { effectsFromFacts, civilBarrierEffects } from "./protocol/effects.ts";
import { canonicalJson } from "./protocol/canonical.ts";

function recordingState(): { state: ProtocolState; calls: string[] } {
  const base = baseState();
  const calls: string[] = [];
  const catalogResolver: CatalogResolver = {
    ...base.catalogResolver,
    stockCode(id, path = "StockId") {
      calls.push(path);
      return base.catalogResolver.stockCode(id, path);
    },
  };
  return { state: { ...base, catalogResolver }, calls };
}

function engineUpdateCalls(calls: readonly string[]): number {
  // 每次整包翻译都会恰好访问一次权威快照市场；逐 StockId 调用次数随后仍可增长。
  return calls.filter((path) => path === "EngineUpdate.TickBatch.frames[0].timeseries_payload.markets"
    || path === "EngineUpdate.CivilUpdate.refresh.snapshot.markets").length;
}

function expectedNormalizedUpdate(state: ProtocolState, update: unknown) {
  return normalizeEngineUpdate(translateEngineUpdate(parseEngineUpdate(update), "EngineUpdate", state.catalogResolver));
}

test("Given three frames including an empty one, when reduced, then every frame and timeseries survives", () => {
  const result = reduceEngineUpdate(
    baseState(),
    "generation-1",
    tickBatch([frame(1, 0, [0]), frame(2, 1, []), frame(3, 1, [2])], snapshot(3, 2)),
  );

  assert.equal(result.kind, "applied");
  assert.deepEqual(result.state.intraday.map((item) => [item.tick, item.seqFrom, item.seqTo]), [[1, 0, 1], [2, 1, 1], [3, 1, 2]]);
});

test("Given facts and events reversed together, when replayed, then it is exact and emits no effects", () => {
  const update = tickBatch([frame(1, 0, [0, 1])], snapshot(1, 2));
  const first = reduceEngineUpdate(baseState(), "generation-1", update);
  assert.equal(first.kind, "applied");
  const original = firstFrame(update.TickBatch);
  const reversed = tickBatch([{
    ...original,
    facts: [...recordArray(original.facts, "facts")].reverse(),
  }], snapshot(1, 2));

  const retried = reduceEngineUpdate(first.state, "generation-1", reversed);

  assert.equal(retried.kind, "exact-retry");
  assert.deepEqual(retried.effects, []);
});

test("Given an event-fact pair moved between valid frames, when replayed, then it rejects changed tick boundaries", () => {
  const original = tickBatch([frame(1, 0, [0]), frame(2, 1, [1])], snapshot(2, 2));
  const first = reduceEngineUpdate(baseState(), "generation-1", original);
  assert.equal(first.kind, "applied");

  assert.throws(
    () => reduceEngineUpdate(first.state, "generation-1", tickBatch([
      frame(1, 0, [1]),
      frame(2, 1, [0]),
    ], snapshot(2, 2))),
    { code: "PROTOCOL_REPLAY" },
  );
});

test("Given a coherent mutation ending at an accepted cursor, when replayed, then it rejects PROTOCOL_REPLAY", () => {
  const accepted = reduceEngineUpdate(baseState(), "generation-1", tickBatch([frame(1, 0, [0])], snapshot(1, 1)));
  assert.equal(accepted.kind, "applied");

  assert.throws(
    () => reduceEngineUpdate(accepted.state, "generation-1", tickBatch([frame(1, 0, [1])], snapshot(1, 1))),
    { code: "PROTOCOL_REPLAY" },
  );
});

test("Given missing, duplicate, or mutated facts, when reduced, then input state remains unchanged", () => {
  const state = baseState();
  const valid = tickBatch([frame(1, 0, [0, 1])], snapshot(1, 2));
  const current = firstFrame(valid.TickBatch);
  const facts = recordArray(current.facts, "facts");
  const missingFact = tickBatch([{ ...current, facts: [facts[0] ?? {}] }], snapshot(1, 2));
  const duplicateFact = tickBatch([{ ...current, facts: [facts[0] ?? {}, facts[0] ?? {}] }], snapshot(1, 1));
  const original = facts[0];
  if (original === undefined) throw new Error("test fixture invalid");
  const originalKey = original.key;
  if (originalKey === undefined || !isJsonRecord(originalKey)) throw new Error("test fixture key invalid");
  // 载荷身份篡改负例：key 的实体与事件映射断裂（原 canonical payload 比对的等价负例）
  const mutatedFact = tickBatch([{
    ...current,
    facts: [{
      ...original,
      key: { ...originalKey, entity: { Account: "1" } },
    }, facts[1] ?? {}],
  }], snapshot(1, 2));

  for (const malformed of [missingFact, duplicateFact, mutatedFact]) {
    assert.throws(() => reduceEngineUpdate(state, "generation-1", malformed), { code: "PROTOCOL_MALFORMED" });
    assert.deepEqual(state.cursor, { generation: "generation-1", tick: 0, seq: 0 });
  }
});

test("Given a snapshot mismatch or cursor gap, when reduced, then input state remains unchanged", () => {
  const state = baseState();
  const snapshotSequenceMismatch = tickBatch([frame(1, 0, [0])], snapshot(1, 2));
  const snapshotTickMismatch = tickBatch([frame(1, 0, [0])], snapshot(2, 1));
  const cursorGap = tickBatch([frame(2, 1, [0])], snapshot(2, 2));

  for (const malformed of [snapshotSequenceMismatch, snapshotTickMismatch, cursorGap]) {
    assert.throws(() => reduceEngineUpdate(state, "generation-1", malformed));
    assert.deepEqual(state.cursor, { generation: "generation-1", tick: 0, seq: 0 });
  }
});

test("Given a tick or sequence gap inside one batch, when reduced, then the whole batch is rejected", () => {
  const state = baseState();
  const tickGap = tickBatch([frame(1, 0, [0]), frame(3, 1, [1])], snapshot(3, 2));
  const sequenceGap = tickBatch([frame(1, 0, [0]), frame(2, 2, [1])], snapshot(2, 3));

  for (const malformed of [tickGap, sequenceGap]) {
    assert.throws(() => reduceEngineUpdate(state, "generation-1", malformed), { code: "PROTOCOL_MALFORMED" });
    assert.deepEqual(state.cursor, { generation: "generation-1", tick: 0, seq: 0 });
  }
});

test("Given reversed fact arrays, when reduced, then effects and canonical state are invariant", () => {
  const original = tickBatch([frame(1, 0, [0, 1])], snapshot(1, 2));
  const current = firstFrame(original.TickBatch);
  const reversed = tickBatch([{
    ...current,
    facts: [...recordArray(current.facts, "facts")].reverse(),
  }], snapshot(1, 2));

  const left = reduceEngineUpdate(baseState(), "generation-1", original);
  const right = reduceEngineUpdate(baseState(), "generation-1", reversed);

  assert.equal(left.kind, "applied");
  assert.equal(right.kind, "applied");
  assert.deepEqual(left.effects, right.effects);
  assert.deepEqual(left.state.intraday, right.state.intraday);
  assert.deepEqual(left.effects.map((effect) => effect.kind), ["notice", "notice", "automatic-order"]);
});

test("Given JSON and WASM Map forms, when reduced, then they produce equal state", () => {
  const json = tickBatch([frame(1, 0, [0])], snapshot(1, 1));
  const wasm: JsonRecord = {
    TickBatch: new Map<string, JsonValue>([
      ["frames", [frame(1, 0, [0])]],
      ["runtime_snapshot", snapshot(1, 1)],
    ]),
  };

  const jsonResult = reduceEngineUpdate(baseState(), "generation-1", json);
  const wasmResult = reduceEngineUpdate(baseState(), "generation-1", wasm);

  assert.equal(jsonResult.kind, "applied");
  assert.equal(wasmResult.kind, "applied");
  assert.deepEqual(jsonResult.state, wasmResult.state);
});

test("Given null final snapshot or a valid empty frame, when reduced, then the cursor advances without replacing authority", () => {
  const state = baseState();
  const withoutSnapshot = reduceEngineUpdate(state, "generation-1", tickBatch([frame(1, 0, [0])], null));
  assert.equal(withoutSnapshot.kind, "applied");
  assert.deepEqual(withoutSnapshot.state.snapshot, state.snapshot);

  const empty = reduceEngineUpdate(baseState(), "generation-1", tickBatch([frame(1, 0, [])], snapshot(1, 0)));
  assert.equal(empty.kind, "applied");
  assert.deepEqual(empty.state.intraday.map((item) => [item.tick, item.seqFrom, item.seqTo, item.events.length]), [[1, 0, 0, 0]]);
});

test("applied TickBatch translates the whole EngineUpdate only once for full snapshot, null and delta", () => {
  const delta = {
    seq_from: 0, seq_to: 1, tick: 1, day: 0, phase: "Continuous",
    mirror_origin: snapshot(1, 1)["mirror_origin"],
    accounts: {}, working_orders: { reset: true, upserts: [], removed: [] },
  };
  const updates = [
    tickBatch([frame(1, 0, [0])], snapshot(1, 1)),
    tickBatch([frame(1, 0, [0])], null),
    tickBatch([frame(1, 0, [0])], null, delta),
  ];
  for (const update of updates) {
    const { state, calls } = recordingState();
    const result = reduceEngineUpdate(state, "generation-1", update);
    assert.equal(result.kind, "applied");
    assert.equal(engineUpdateCalls(calls), 1, "appliedState 必须复用已翻译归一化的同一 EngineUpdate");
    calls.length = 0;
    const retry = reduceEngineUpdate(result.state, "generation-1", update);
    assert.equal(retry.kind, "exact-retry");
    assert.equal(retry.state, result.state);
    assert.deepEqual(retry.update, result.update);
    assert.deepEqual(retry.effects, []);
    assert.equal(engineUpdateCalls(calls), 1, "exact-retry 仍须返回同一次翻译归一化的 update");
  }
});

test("applied CivilUpdate translates the whole EngineUpdate only once", () => {
  const prior = reduceEngineUpdate(baseState(), "generation-1", tickBatch([frame(1, 0, [0])], snapshot(1, 1)));
  const { state, calls } = recordingState();
  const result = reduceEngineUpdate({ ...prior.state, catalogResolver: state.catalogResolver }, "generation-1", civilUpdate());
  assert.equal(result.kind, "applied");
  assert.equal(engineUpdateCalls(calls), 1, "CivilUpdate refresh 必须复用第一次翻译与归一化结果");
});

test("TickBatch update/state/effects equal the independently translated normalized result without mutating input", () => {
  const delta = {
    seq_from: 0, seq_to: 2, tick: 2, day: 0, phase: "Continuous",
    mirror_origin: snapshot(2, 2)["mirror_origin"],
    accounts: {}, working_orders: { reset: true, upserts: [], removed: [] },
  };
  const updates = [
    tickBatch([frame(1, 0, [0, 1]), frame(2, 2, [0])], snapshot(2, 3)),
    tickBatch([frame(1, 0, [0, 1]), frame(2, 2, [])], snapshot(2, 2)),
    tickBatch([frame(1, 0, [0]), frame(2, 1, [])], null),
    tickBatch([frame(1, 0, [0]), frame(2, 1, [0])], null, delta),
  ];
  for (const update of updates) {
    const { state } = recordingState();
    const updateBefore = structuredClone(update);
    const snapshotBefore = canonicalJson(state.snapshot);
    const intradayBefore = canonicalJson(state.intraday);
    const acceptedBefore = structuredClone(state.accepted);
    const expectedUpdate = expectedNormalizedUpdate(state, update);
    const result = reduceEngineUpdate(state, "generation-1", update);
    assert.equal(result.kind, "applied");
    assert.equal(result.update.kind, "tick-batch");
    if (expectedUpdate.kind !== "tick-batch") throw new Error("test fixture invalid");
    assert.deepEqual(result.update, expectedUpdate);
    assert.deepEqual(result.state.intraday, expectedUpdate.frames);
    const finalFrame = expectedUpdate.frames.at(-1);
    if (finalFrame === undefined) throw new Error("test fixture invalid");
    assert.deepEqual(result.state.accepted, {
      size: 1, head: { tick: finalFrame.tick, seq: finalFrame.seqTo, update: expectedUpdate, previous: null },
    });
    assert.equal(result.state.accepted.head?.update, result.update);
    assert.equal(reduceEngineUpdate(result.state, "generation-1", update).kind, "exact-retry");
    assert.equal(result.state.cursor.generation, "generation-1");
    assert.deepEqual(result.state.cursor, { generation: "generation-1", tick: 2, seq: finalFrame.seqTo });
    if (expectedUpdate.runtimeSnapshot !== null) {
      assert.equal(result.state.snapshot, result.update.runtimeSnapshot);
      assert.deepEqual(result.state.snapshot, expectedUpdate.runtimeSnapshot);
    } else if (expectedUpdate.runtimeDelta === null) {
      assert.equal(result.state.snapshot, state.snapshot);
    } else {
      assert.deepEqual(result.state.snapshot.tick, expectedUpdate.runtimeDelta.tick);
      assert.deepEqual(result.state.snapshot.seq, expectedUpdate.runtimeDelta.seq_to);
      assert.deepEqual(result.state.snapshot.mirror_origin, expectedUpdate.runtimeDelta.mirror_origin);
      assert.deepEqual(result.state.snapshot.accounts, state.snapshot.accounts);
    }
    assert.deepEqual(result.effects, expectedUpdate.frames.flatMap((item) => effectsFromFacts(item.facts, item.continuousPoints, item.tick)));
    assert.deepEqual(update, updateBefore);
    assert.equal(canonicalJson(state.snapshot), snapshotBefore);
    assert.equal(canonicalJson(state.intraday), intradayBefore);
    assert.deepEqual(state.accepted, acceptedBefore);
    assert.deepEqual(state.cursor, { generation: "generation-1", tick: 0, seq: 0 });
  }
});

test("CivilUpdate update/state/effects reuse refresh snapshot and preserve input immutability", () => {
  const prior = reduceEngineUpdate(baseState(), "generation-1", tickBatch([frame(1, 0, [0])], snapshot(1, 1)));
  const { state } = recordingState();
  const update = civilUpdate();
  const updateBefore = structuredClone(update);
  const stateBefore = { ...prior.state, catalogResolver: state.catalogResolver };
  const snapshotBefore = canonicalJson(stateBefore.snapshot);
  const expectedUpdate = expectedNormalizedUpdate(stateBefore, update);
  const result = reduceEngineUpdate(stateBefore, "generation-1", update);
  assert.equal(result.kind, "applied");
  assert.equal(result.update.kind, "civil-update");
  if (expectedUpdate.kind !== "civil-update") throw new Error("test fixture invalid");
  assert.deepEqual(result.update, expectedUpdate);
  assert.equal(result.update.refresh, result.update.update.refresh);
  assert.equal(result.state.snapshot, result.update.refresh.snapshot);
  assert.deepEqual(result.state.securities, result.update.refresh.securities);
  assert.deepEqual(result.state.publicPublicationIds, result.update.refresh.public_publication_ids);
  assert.deepEqual(result.state.cursor, { generation: "generation-1", tick: 1, seq: 2 });
  assert.deepEqual(result.state.intraday, []);
  assert.equal(result.state.accepted.size, 1);
  assert.deepEqual(result.state.playerWorkingOrders, {});
  assert.equal(result.state.playerOrdersReady, false);
  assert.deepEqual(result.effects, [
    ...effectsFromFacts(result.update.update.facts, {}, result.update.update.tick),
    ...civilBarrierEffects(result.update.update.kinds),
  ]);
  assert.deepEqual(update, updateBefore);
  assert.equal(canonicalJson(stateBefore.snapshot), snapshotBefore);
  assert.deepEqual(stateBefore.cursor, { generation: "generation-1", tick: 1, seq: 1 });
  assert.equal(stateBefore.accepted.size, 1);
  assert.equal(stateBefore.intraday.length, 1);
});

test("实时日结只接收收盘结果，和携带日内帧的完整更新产生相同状态和交易效果", () => {
  const state = reduceEngineUpdate(baseState(), "generation-1", tickBatch([frame(1, 0, [0])], snapshot(1, 1))).state;
  const full = civilUpdate();
  const expected = reduceEngineUpdate(state, "generation-1", full);
  const { CivilUpdate: payload } = JSON.parse(JSON.stringify(full));
  payload.refresh.intraday = [];
  const compact = { CivilSettlement: payload };
  assert.throws(() => reduceEngineUpdate(state, "generation-1", { CivilSettlement: structuredClone(full).CivilUpdate }), /不得重复携带/);
  const actual = reduceEngineUpdate(state, "generation-1", compact);
  assert.deepEqual(actual.state.snapshot, expected.state.snapshot);
  assert.deepEqual(actual.state.cursor, expected.state.cursor);
  assert.deepEqual(actual.effects, expected.effects);
  assert.deepEqual(actual.state.intraday, []);
  assert.equal(reduceEngineUpdate(actual.state, "generation-1", compact).kind, "exact-retry");
  assert.throws(() => reduceEngineUpdate(state, "generation-1", { CivilUpdate: payload }), /完整日内帧/);
  assert.throws(() => reduceEngineUpdate(baseState(), "generation-1", compact), { code: "PROTOCOL_CURSOR" });
});

test("增长日内历史不复制或读取旧帧，较早的批次重发仍可识别并拒绝冲突", () => {
  const early = tickBatch([frame(1, 0, [0])], snapshot(1, 1));
  const first = reduceEngineUpdate(baseState(), "generation-1", early);
  const prior = { ...first.state, get intraday(): never { throw new Error("追加时不应展开整日历史"); } };
  const second = reduceEngineUpdate(prior, "generation-1", tickBatch([frame(2, 1, [1])], snapshot(2, 2)));
  assert.deepEqual(second.state.intraday.map(item => item.tick), [1, 2]);
  assert.deepEqual(first.state.intraday.map(item => item.tick), [1]);
  const retry = reduceEngineUpdate(second.state, "generation-1", early);
  assert.equal(retry.kind, "exact-retry");
  assert.equal(retry.state, second.state);
  assert.deepEqual(retry.effects, []);
  assert.throws(() => reduceEngineUpdate(second.state, "generation-1", tickBatch([frame(1, 0, [1])], snapshot(1, 1))), { code: "PROTOCOL_REPLAY" });
});
