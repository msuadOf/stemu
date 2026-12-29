import assert from "node:assert/strict";
import { test } from "vitest";
import { parseSnapshot } from "../../save/schema/market.ts";
import { parseSnapshotRaw } from "./parse.ts";

function makeBaseRawSnapshot() {
  return {
    seq: 250338,
    tick: 15300,
    day: 2,
    phase: "CallAuction",
    markets: {
      "510300": {
        last_price: "395",
        last_close: "400",
        best_bid: "394",
        best_ask: "395",
        bids: [["394", 1000]],
        asks: [["395", 1000]],
      },
    },
    accounts: {
      "0": {
        cash: "1000000000000",
        positions: {},
        reserved_cash: "0",
        reserved_sell_qty: {},
      },
    },
    daily_candles: {},
    active_daily_candles: {},
    etf_market: {
      code: "510300",
      iopv: "400",
      premium_bp: -125,
      market_maker_inventory: 5_200_000_000,
      hedging_enabled: true,
      issued_shares: 5_000_000_000,
      basket_unit_shares: 1_000_000,
      total_created_baskets: 5000,
      total_redeemed_baskets: 0,
      pcf: [{ code: "600101", shares_per_basket: 112_200 }],
    },
    stabilization_fund: {
      target_code: "510300",
      mode: "Idle",
      inventory_exhausted: false,
      anchor_price: "400",
      cash: "1000000000000",
      shares: 6_000_000_000,
      sellable_shares: 6_000_000_000,
      avg_cost: "400",
      daily_buy_amount: "0",
      daily_sell_amount: "0",
      total_buy_amount: "0",
      total_sell_amount: "0",
    },
  };
}

test("协议 Snapshot 解析允许 ETF 折价（负 premium_bp）与超过 u32 上限的 u64 发行份额", { timeout: 10000 }, () => {
  const protocolSnapshot = {
    ...makeBaseRawSnapshot(),
    mirror_origin: {
      authority_epoch: 1,
      install_sequence: 1,
      source_tick: 15300,
      source_generation: 1,
      day_end_stage: "day_end_committed",
      non_tick_revision: 0,
      mirror_phase: "CallAuction",
    },
  };
  const parsed = parseSnapshotRaw(protocolSnapshot, "EngineUpdate.CivilSettlement.refresh.snapshot");
  assert.equal(parsed.etf_market?.premium_bp, -125);
  assert.equal(parsed.etf_market?.hedging_enabled, true);
  const disabled = { ...protocolSnapshot.etf_market, hedging_enabled: false };
  const snapshot = parseSnapshotRaw({ ...protocolSnapshot, etf_market: disabled }, "snapshot");
  assert.equal(snapshot.etf_market?.hedging_enabled, false);
  assert.equal(parsed.etf_market?.market_maker_inventory, 5_200_000_000);
  assert.equal(parsed.etf_market?.issued_shares, 5_000_000_000);
  assert.equal(parsed.stabilization_fund?.target_code, "510300");
  assert.equal(parsed.stabilization_fund?.shares, 6_000_000_000);
  assert.equal(parsed.stabilization_fund?.sellable_shares, 6_000_000_000);
});

test("存档 Snapshot schema 允许携带 etf_market（含负 premium_bp）与 stabilization_fund", { timeout: 10000 }, () => {
  const raw = makeBaseRawSnapshot();
  const parsed = parseSnapshot(raw, "snapshot");
  assert.equal(parsed.day, 2);
  const disabled = { ...raw.etf_market, hedging_enabled: false };
  assert.deepEqual(parseSnapshot({ ...raw, etf_market: disabled }, "snapshot").etf_market, disabled);
});

test("平准基金旧档升级后明确标出累计成交范围，金额保留分字符串", { timeout: 10000 }, () => {
  const raw = makeBaseRawSnapshot();
  const fund = { ...raw.stabilization_fund, partial_turnover: true, total_buy_amount: "9007199254740993" };
  const parsed = parseSnapshot({ ...raw, stabilization_fund: fund }, "snapshot");
  assert.deepEqual(parsed.stabilization_fund, fund);
  const live = {
    ...raw,
    mirror_origin: {
      authority_epoch: 1,
      install_sequence: 1,
      source_tick: 15300,
      source_generation: 1,
      day_end_stage: "day_end_committed",
      non_tick_revision: 0,
      mirror_phase: "CallAuction",
    },
    stabilization_fund: fund,
  };
  assert.deepEqual(parseSnapshotRaw(live, "snapshot").stabilization_fund, fund);
  assert.throws(
    () => parseSnapshotRaw({ ...live, stabilization_fund: { ...fund, partial_turnover: 1 } }, "snapshot"),
    /partial_turnover/,
  );
});
