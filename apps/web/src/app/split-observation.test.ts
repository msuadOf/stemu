import assert from "node:assert/strict";
import { test } from "vitest";
import { playerOutcomeFacts, splitObservation } from "./split-observation.ts";
import type { CodedEventFact } from "../host/protocol/stock-identity.ts";

const key = { seq: 1, local_event_index: 0 } as unknown as CodedEventFact["key"];
const fact = (event: CodedEventFact["event"]): CodedEventFact => ({ key, event });

test("只提取本人账户的受理、拒绝、撤单与主动成交回执", { timeout: 10000 }, () => {
  const facts = [
    fact({ OrderAccepted: { seq: 1, account: "0", code: "600101", id: 7, side: "Sell", price: "1000", remaining_qty: 100 } }),
    fact({ OrderAccepted: { seq: 2, account: "12", code: "600101", id: 8, side: "Buy", price: "1000", remaining_qty: 100 } }),
    fact({ IntentRejected: { seq: 3, account: "0", code: "002156", reason: "InsufficientCash" } as never }),
    fact({ OrderCanceled: { seq: 4, account: "0", code: "600101", id: 7, remaining_qty: 0 } }),
    fact({ Trade: { seq: 5, code: "600101", price: "1000", qty: 100, maker: "0", taker: "9" } }),
    fact({ Trade: { seq: 6, code: "600101", price: "1000", qty: 100, maker: "9", taker: "0" } }),
  ];
  assert.deepEqual(playerOutcomeFacts(facts), [
    { kind: "accepted", code: "600101", side: "Sell" },
    { kind: "rejected", code: "002156" },
    { kind: "canceled", code: "600101" },
    { kind: "traded", code: "600101" },
  ]);
});

test("活动委托未同步时为 null，已同步时列出代码与方向", { timeout: 10000 }, () => {
  const orders = { 7: { id: 7, code: "600101", side: "Sell" as const, price: "1000", remainingQty: 100, venue: "Continuous" as const, frozen: "Shares" as const } };
  assert.equal(splitObservation({ frames: [], playerWorkingOrders: orders, playerOrdersReady: false }).workingOrders, null);
  assert.deepEqual(splitObservation({ frames: [], playerWorkingOrders: orders, playerOrdersReady: true }).workingOrders, [{ code: "600101", side: "Sell" }]);
});
