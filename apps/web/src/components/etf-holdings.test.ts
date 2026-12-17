import { describe, expect, test } from "vitest";
import { computeEtfPrevCloseHoldingWeightPct } from "./etf-holdings";

describe("computeEtfPrevCloseHoldingWeightPct", () => {
  test("按上个交易日收盘价与 PCF 股数计算持仓占比而非初始权重", () => {
    const pcf = [
      { code: "600101", shares_per_basket: 1000 },
      { code: "002156", shares_per_basket: 500 },
    ];
    // 600101 昨收 20.00 元 -> 20,000 元；002156 昨收 40.00 元 -> 20,000 元 => 各占 50.00%
    const weights = computeEtfPrevCloseHoldingWeightPct(pcf, {
      "600101": { last_close: "2000" },
      "002156": { last_close: "4000" },
    });
    expect(weights.get("600101")).toBeCloseTo(50, 2);
    expect(weights.get("002156")).toBeCloseTo(50, 2);

    // 若次日 600101 涨至 30.00 元、002156 跌至 20.00 元 -> 30,000 vs 10,000 => 75.00% vs 25.00%
    const nextDay = computeEtfPrevCloseHoldingWeightPct(pcf, {
      "600101": { last_close: "3000" },
      "002156": { last_close: "2000" },
    });
    expect(nextDay.get("600101")).toBeCloseTo(75, 2);
    expect(nextDay.get("002156")).toBeCloseTo(25, 2);
  });

  test("缺少任意成份股上日收盘价时返回空 Map 不静默回退", () => {
    const weights = computeEtfPrevCloseHoldingWeightPct(
      [
        { code: "600101", shares_per_basket: 1000 },
        { code: "002156", shares_per_basket: 500 },
      ],
      { "600101": { last_close: "2000" } },
    );
    expect(weights.size).toBe(0);
  });
});
