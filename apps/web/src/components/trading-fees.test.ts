import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import {
  applyTradingFeesDraft,
  formatTradingFeesSummary,
  parseTradingFeesDraft,
  TRADING_FEES_PRESETS,
  tradingFeesDraftOf,
} from "./trading-fees.ts";

describe("trading fees draft", () => {
  it("extracts A-share standard defaults from DEFAULT_SETUP", () => {
    const draft = tradingFeesDraftOf(DEFAULT_SETUP);
    assert.deepEqual(draft, TRADING_FEES_PRESETS["a-share-standard"].draft);
  });

  it("applies zero-fees preset cleanly without hidden minimum commission", () => {
    const next = applyTradingFeesDraft(DEFAULT_SETUP, TRADING_FEES_PRESETS["zero-fees"].draft);
    assert.equal(next.config.commission_rate, 0);
    assert.equal(next.config.commission_min, "0");
    assert.equal(next.config.stamp_tax_rate, 0);
    assert.match(formatTradingFeesSummary(next.config), /佣金免收（0%）.*印花税免收（0%）/);
  });

  it("supports custom percentage rates and custom minimum commission", () => {
    const next = applyTradingFeesDraft(DEFAULT_SETUP, {
      commissionEnabled: true,
      commissionRatePct: "0.03",
      commissionMinMode: "custom",
      commissionMinYuan: "2.50",
      stampTaxEnabled: true,
      stampTaxRatePct: "0.1",
    });
    assert.equal(next.config.commission_rate, 0.0003);
    assert.equal(next.config.commission_min, "250");
    assert.equal(next.config.stamp_tax_rate, 0.001);
  });

  it("forces stamp tax to zero when company Exempt mode locks it", () => {
    const parsed = parseTradingFeesDraft(TRADING_FEES_PRESETS["a-share-standard"].draft, true);
    assert.equal(parsed.kind, "valid");
    if (parsed.kind === "valid") {
      assert.equal(parsed.stamp_tax_rate, 0);
      assert.equal(parsed.commission_rate, 0.00025);
    }
  });

  it("explicitly rejects negative, non-numeric, or out-of-range fee drafts", () => {
    for (const bad of [
      { ...TRADING_FEES_PRESETS["a-share-standard"].draft, commissionRatePct: "-0.1" },
      { ...TRADING_FEES_PRESETS["a-share-standard"].draft, commissionRatePct: "abc" },
      { ...TRADING_FEES_PRESETS["a-share-standard"].draft, commissionRatePct: "15" },
      { ...TRADING_FEES_PRESETS["a-share-standard"].draft, commissionMinMode: "custom" as const, commissionMinYuan: "1.234" },
      { ...TRADING_FEES_PRESETS["a-share-standard"].draft, stampTaxRatePct: "" },
    ]) {
      const parsed = parseTradingFeesDraft(bad);
      assert.equal(parsed.kind, "invalid", `expected invalid for ${JSON.stringify(bad)}`);
      assert.throws(() => applyTradingFeesDraft(DEFAULT_SETUP, bad));
    }
  });
});
