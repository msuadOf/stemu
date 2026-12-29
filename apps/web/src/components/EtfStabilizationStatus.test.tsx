// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import type { StabilizationFundView } from "../types/engine.ts";
import { EtfStabilizationStatus } from "./EtfStabilizationStatus.tsx";

afterEach(cleanup);

test("托底中允许零成交，旧版估算和迁移后的成交范围不可混用", { timeout: 10000 }, () => {
  const fund: StabilizationFundView = {
    target_code: "510300", mode: "Support", inventory_exhausted: false,
    anchor_price: "401", cash: "2500000000", shares: 2500000, sellable_shares: 2500000,
    daily_buy_amount: "0", daily_sell_amount: "0", total_buy_amount: "0", total_sell_amount: "0",
  };
  const { container, getByRole, rerender } = render(
    <EtfStabilizationStatus stabilizationFund={{ ...fund, partial_turnover: false }} />,
  );
  fireEvent.click(getByRole("button"));
  assert.match(container.textContent, /当日成交（买入 \/ 卖出）0 \/ 0元/);
  assert.match(container.textContent, /累计成交（买入 \/ 卖出）0 \/ 0元/);
  rerender(<EtfStabilizationStatus stabilizationFund={{ ...fund, partial_turnover: true, total_buy_amount: "12345" }} />);
  assert.match(container.textContent, /旧档升级后累计成交（买入 \/ 卖出）123\.45 \/ 0元/);
  rerender(<EtfStabilizationStatus stabilizationFund={fund} />);
  assert.match(container.textContent, /累计动作估算/);
  assert.doesNotMatch(container.textContent, /累计成交/);
});
