// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import type { MarketMonitorSnapshot } from "../host/market-monitor.ts";
import { MarketMonitorPanel } from "./MarketMonitorPanel.tsx";

afterEach(cleanup);

const sampleSnapshot: MarketMonitorSnapshot = {
  civil_date: "2030-01-03",
  trading_day: 2,
  phase: "DayEnd",
  initial_total_cash: "500000000000",
  current_total_cash: "499500000000",
  current_total_market_value: "120000000000",
  total_accounts: 20032,
  empty_position_accounts: 4000,
  holding_accounts: 16032,
  categories: [
    { kind: "Player", account_count: 1, empty_accounts: 1, holding_accounts: 0, total_cash: "100000000000", total_market_value: "0", total_shares: "0" },
    { kind: "Retail", account_count: 20000, empty_accounts: 3999, holding_accounts: 16001, total_cash: "250000000000", total_market_value: "60000000000", total_shares: "60000000" },
    { kind: "Inst", account_count: 25, empty_accounts: 0, holding_accounts: 25, total_cash: "120000000000", total_market_value: "50000000000", total_shares: "50000000" },
    { kind: "Hot", account_count: 6, empty_accounts: 0, holding_accounts: 6, total_cash: "29500000000", total_market_value: "10000000000", total_shares: "10000000" },
  ],
  position_buckets: [
    { label: "空仓 (0%)", account_count: 4000 },
    { label: "轻仓 (0–25%)", account_count: 6000 },
    { label: "中低仓 (25–50%)", account_count: 5000 },
    { label: "中高仓 (50–75%)", account_count: 3000 },
    { label: "重仓 (75–100%)", account_count: 2032 },
  ],
  stocks: [
    { code: "600101", last_price: "1120", float_shares: 3571428571, holder_accounts: 12000, player_shares: 0, retail_shares: 1500000000, inst_shares: 2000000000, hot_shares: 71428571 },
  ],
};

test("MarketMonitorPanel 展示全市场资金、变化额、空仓人数、仓位分布与分股持仓，并支持手动刷新", () => {
  const onRefresh = vi.fn();
  const view = render(
    <MarketMonitorPanel snapshot={sampleSnapshot} loading={false} error={null} onRefresh={onRefresh} />,
  );
  assert.ok(view.getByText(/2030-01-03.*第 2 交易日.*日终结算/));
  assert.ok(view.getByText(/50\.00 亿元/));
  assert.ok(view.getByText(/49\.95 亿元/));
  assert.ok(view.getByText(/较开局变化：-500\.00 万元/));
  assert.ok(view.getByText(/4,000 空仓/));
  assert.ok(view.getByText(/稳健实业 600101/));

  fireEvent.click(view.getByRole("button", { name: "刷新监控" }));
  assert.equal(onRefresh.mock.calls.length, 1);
});

test("MarketMonitorPanel 显式呈现错误与读档无初始基准状态", () => {
  const view = render(
    <MarketMonitorPanel
      snapshot={{ ...sampleSnapshot, initial_total_cash: null, phase: "InitialBaseline" }}
      loading={false}
      error="连接超时"
      onRefresh={() => {}}
    />,
  );
  assert.ok(view.getByRole("alert").textContent?.includes("连接超时"));
  assert.ok(view.getByText("读档无初始基准"));
});

test("市场监控用整数分舍入，并显示万亿档", () => {
  const view = render(<MarketMonitorPanel snapshot={{
    ...sampleSnapshot, current_total_cash: "1005000", current_total_market_value: "625000000000000",
  }} loading={false} error={null} onRefresh={() => {}} />);
  assert.ok(view.getByText("1.01 万元"));
  assert.ok(view.getByText("6.25 万亿元"));
});
