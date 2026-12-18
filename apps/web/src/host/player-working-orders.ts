import { parseMoney, compareMoney } from "../utils/money.ts";
import type { Cents } from "../types/engine.ts";
import type { CatalogResolver } from "./catalog-resolver.ts";
import { wireExactKeys, wireRecord, wireSafeNonNegInt } from "./wire-codec.ts";

export type PlayerWorkingOrder = {
  readonly id: number;
  readonly code: string;
  readonly side: "Buy" | "Sell";
  readonly price: Cents;
  readonly remainingQty: number;
  readonly venue: "Auction" | "Continuous";
  readonly frozen: "Cash" | "Shares";
};

const record = (value: unknown, path: string) => wireRecord(value, path, TypeError);
const nonnegativeSafeInteger = (value: unknown, path: string) => wireSafeNonNegInt(value, path, TypeError);

export function normalizePlayerWorkingOrders(value: unknown, identity: CatalogResolver): readonly PlayerWorkingOrder[] {
  if (!Array.isArray(value)) throw new TypeError("玩家活动委托必须是数组");
  return value.map((item, index) => {
    const path = `玩家活动委托[${index}]`;
    const order = record(item, path);
    const expected = ["id", "code", "side", "price", "remainingQty", "venue", "frozen"];
    wireExactKeys(order, expected, path, `${path} 字段不符合 DTO 契约`, TypeError);
    // wire 的 code 为数值 StockId（ADR 0041）；摄入时译回非空代码串。
    if (typeof order.code !== "number" || !Number.isSafeInteger(order.code) || order.code < 0) throw new TypeError(`${path}.code 必须是数值 StockId`);
    if (order.side !== "Buy" && order.side !== "Sell") throw new TypeError(`${path}.side 无效`);
    if (order.venue !== "Auction" && order.venue !== "Continuous") throw new TypeError(`${path}.venue 无效`);
    if (order.frozen !== "Cash" && order.frozen !== "Shares") throw new TypeError(`${path}.frozen 无效`);
    if (order.frozen !== (order.side === "Buy" ? "Cash" : "Shares")) throw new TypeError(`${path}.frozen 与 side 不一致`);
    const price = parseMoney(order.price, `${path}.price`);
    if (compareMoney(price, "0") <= 0) throw new TypeError(`${path}.price 必须是正数（Money 原始分值）`);
    const remainingQty = nonnegativeSafeInteger(order.remainingQty, `${path}.remainingQty`);
    if (remainingQty === 0) throw new TypeError(`${path}.remainingQty 必须是正股数`);
    if (remainingQty > 0xffff_ffff) throw new TypeError(`${path}.remainingQty 必须是 u32`);
    return {
      id: nonnegativeSafeInteger(order.id, `${path}.id`),
      code: identity.stockCode(order.code, `${path}.code`),
      side: order.side,
      price,
      remainingQty,
      venue: order.venue,
      frozen: order.frozen,
    };
  });
}
