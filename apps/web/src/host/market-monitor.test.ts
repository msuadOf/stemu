import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { defaultCatalogFixture } from "./catalog-test-fixture.ts";
import { parseMarketMonitor } from "./market-monitor.ts";

const validWire = {
  civil_date: "2030-01-02",
  trading_day: 1,
  phase: "DayEnd",
  initial_total_cash: "5000000000",
  current_total_cash: "4998000000",
  current_total_market_value: "1200000000",
  total_accounts: 14,
  empty_position_accounts: 4,
  holding_accounts: 10,
  categories: [
    { kind: "Player", account_count: 1, empty_accounts: 1, holding_accounts: 0, total_cash: "1000000000", total_market_value: "0", total_shares: "0" },
    { kind: "Retail", account_count: 10, empty_accounts: 3, holding_accounts: 7, total_cash: "2000000000", total_market_value: "600000000", total_shares: "600000" },
    { kind: "Inst", account_count: 2, empty_accounts: 0, holding_accounts: 2, total_cash: "1500000000", total_market_value: "500000000", total_shares: "500000" },
    { kind: "Hot", account_count: 1, empty_accounts: 0, holding_accounts: 1, total_cash: "498000000", total_market_value: "100000000", total_shares: "100000" },
  ],
  position_buckets: [
    { label: "空仓 (0%)", account_count: 4 },
    { label: "轻仓 (0–25%)", account_count: 5 },
    { label: "中低仓 (25–50%)", account_count: 3 },
    { label: "中高仓 (50–75%)", account_count: 1 },
    { label: "重仓 (75–100%)", account_count: 1 },
  ],
  stocks: [
    { code: 3, last_price: "1000", float_shares: 1200000, holder_accounts: 10, player_shares: 0, retail_shares: 600000, inst_shares: 500000, hot_shares: 100000 },
  ],
};

describe("parseMarketMonitor", () => {
  it("parses valid payload and translates StockId to StockCode", () => {
    const parsed = parseMarketMonitor(validWire, defaultCatalogFixture);
    assert.equal(parsed.civil_date, "2030-01-02");
    assert.equal(parsed.phase, "DayEnd");
    assert.equal(parsed.initial_total_cash, "5000000000");
    assert.equal(parsed.stocks[0].code, "600101");
  });

  it("explicitly rejects inconsistent account sums or unknown fields", () => {
    assert.throws(
      () => parseMarketMonitor({ ...validWire, empty_position_accounts: 5 }, defaultCatalogFixture),
      /不等于总账户数/,
    );
    assert.throws(
      () => parseMarketMonitor({ ...validWire, extra: 1 }, defaultCatalogFixture),
    );
  });
});
