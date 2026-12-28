import assert from "node:assert/strict";
import { test } from "vitest";
import {
  formatDecimalCentsAsYuan,
  formatCentsAmount,
  yuan,
  yuanSigned,
  formatLotAmount,
  formatSharesAsLots,
  formatYuanAmount,
  rejectionText,
  RecursiveChineseNumberFormatter,
} from "./format.ts";

test("Money 显示保留负数与安全整数外的每一分", { timeout: 10000 }, () => {
  assert.equal(yuan("9007199254740993"), "90071992547409.93");
  assert.equal(yuanSigned("-1"), "-0.01");
  assert.equal(yuanSigned("0"), "+0.00");
  assert.equal(formatCentsAmount("-12500000000"), "-1.25亿");
});

test("无损十进制分值按元和中文数量级显示", () => {
  assert.equal(formatDecimalCentsAsYuan("69900"), "699");
  assert.equal(formatDecimalCentsAsYuan("6990000"), "6.99万");
  assert.equal(formatDecimalCentsAsYuan("900719925474099300"), "9007.2万亿");
  assert.throws(() => formatDecimalCentsAsYuan("9007199254740993.00"), /非负十进制整数/);
});

test("金额从万元开始按四位一组递归显示中文单位", () => {
  assert.equal(formatYuanAmount(9_999.99), "9999.99");
  assert.equal(formatYuanAmount(10_000), "1万");
  assert.equal(formatYuanAmount(300_000), "30万");
  assert.equal(formatYuanAmount(100_000_000), "1亿");
  assert.equal(formatYuanAmount(3_200_000_000_000), "3.2万亿");
  assert.equal(formatYuanAmount(10_000_000_000_000_000), "1亿亿");
  assert.equal(formatYuanAmount(-125_000_000), "-1.25亿");
});

test("交易量先由股换算为手再按同一数量级规则显示", () => {
  assert.equal(formatSharesAsLots(999_999), "9999.99");
  assert.equal(formatSharesAsLots(1_000_000), "1万");
  assert.equal(formatSharesAsLots(10_000_000_000), "1亿");
  assert.equal(formatSharesAsLots(100_000_000_000_000), "1万亿");
  assert.equal(formatLotAmount(125_000_000), "1.25亿");
});

test("格式化器显式拒绝非有限值和配置范围外数值", () => {
  const formatter = new RecursiveChineseNumberFormatter({ minimum: 0, maximum: 100, baseFractionDigits: 2 });
  assert.throws(() => formatter.format(-1), /超出范围/);
  assert.throws(() => formatter.format(101), /超出范围/);
  assert.throws(() => formatter.format(Number.NaN), /超出范围/);
});

test("每一种引擎拒单原因都有明确中文说明", () => {
  assert.equal(rejectionText("PriceCageExceeded"), "委托价格超出连续竞价价格笼子");
  assert.equal(rejectionText("AuctionOrderEntryClosed"), "09:25–09:30 不接受新委托");
  assert.equal(rejectionText("OrderAlreadyFilled"), "委托已全部成交，无法撤单");
});

test("实际协议通知沿用统一拒单文案，NPC 不提示", async () => {
  const { effectsFromFacts } = await import("../host/protocol/effects.ts");
  const key = { phase_rank: 4, entity: { Account: "0" }, source: "Sealed" as const, local_event_index: 1 };
  const event = { IntentRejected: { seq: 1, account: "0", code: "600101", reason: "AuctionOrderEntryClosed" as const } };
  assert.deepEqual(effectsFromFacts([{ key, event }], {}, 1), [
    { kind: "notice", message: "委托被拒：600101 - 09:25–09:30 不接受新委托" },
  ]);
  event.IntentRejected.account = "1";
  assert.deepEqual(effectsFromFacts([{ key, event }], {}, 1), []);
});
