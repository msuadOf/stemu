import { describe, expect, it } from "vitest";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import {
  applyEtfStabilizationDraft,
  DEFAULT_BROAD_ETF_CODE,
  DEFAULT_ETF_STABILIZATION_DRAFT,
  etfStabilizationDraftOf,
} from "./etf-stabilization-draft.ts";

describe("etf-stabilization-draft", () => {
  it("keeps default setup unchanged when disabled", () => {
    const next = applyEtfStabilizationDraft(DEFAULT_SETUP, DEFAULT_ETF_STABILIZATION_DRAFT);
    expect(next.etf_market).toBeUndefined();
    expect(next.stabilization_fund).toBeUndefined();
    expect(next.ticks_per_day).toBe(15_300);
    expect(next.stocks.some((s) => s.code === DEFAULT_BROAD_ETF_CODE)).toBe(false);
  });

  it("injects broad ETF with exact 10000bp weights and optional stabilization fund", () => {
    const next = applyEtfStabilizationDraft(DEFAULT_SETUP, {
      etfEnabled: true,
      hedgingEnabled: true,
      stabilizationEnabled: true,
      stabilizationPreset: "Strong",
      stabilizationInventoryPolicy: "RebalanceToTarget",
      tickGranularity: "1m",
    });
    expect(next.ticks_per_day).toBe(255);
    expect(next.auction_ticks).toBe(15);
    expect(next.closing_auction_ticks).toBe(3);
    expect(next.etf_market).toBeDefined();
    expect(next.etf_market?.etf_code).toBe(DEFAULT_BROAD_ETF_CODE);
    const weightSum = next.etf_market!.constituents.reduce((sum, c) => sum + c.weight_bp, 0);
    expect(weightSum).toBe(10_000);
    expect(next.stabilization_fund).toBeDefined();
    expect(next.stabilization_fund?.target_code).toBe(DEFAULT_BROAD_ETF_CODE);
    expect(next.stabilization_fund?.preset).toBe("Strong");
    expect(next.stabilization_fund?.inventory_policy).toBe("RebalanceToTarget");
    expect(next.stabilization_fund?.target_shares).toBe(100_000_000);

    const restored = etfStabilizationDraftOf(next);
    expect(restored).toEqual({
      etfEnabled: true,
      hedgingEnabled: true,
      stabilizationEnabled: true,
      stabilizationPreset: "Strong",
      stabilizationInventoryPolicy: "RebalanceToTarget",
      tickGranularity: "1m",
    });
  });

  it("rejects enabling stabilization fund without ETF", () => {
    expect(() =>
      applyEtfStabilizationDraft(DEFAULT_SETUP, {
        ...DEFAULT_ETF_STABILIZATION_DRAFT,
        etfEnabled: false,
        stabilizationEnabled: true,
      }),
    ).toThrow(/必须同时启用宽基 ETF/);
  });
});

it("自定义交易日沿用步长展示边界，不改变实际 tick 数", () => {
  for (const [ticks, expected] of [[300, "1m"], [301, "10s"], [2000, "10s"], [2001, "1s"]] as const) {
    const setup = { ...DEFAULT_SETUP, ticks_per_day: ticks };
    expect(etfStabilizationDraftOf(setup).tickGranularity).toBe(expected);
    expect(setup.ticks_per_day).toBe(ticks);
  }
});
