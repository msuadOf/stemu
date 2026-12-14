import assert from "node:assert/strict";
import { test } from "vitest";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { applyNewGameDrafts, reportFrequencyDraftOf } from "./new-game-setup.ts";

const monthly = { Monthly: { schedule: { Preset: { preset: "FirstDayEvening", delay: "None" } } } } as const;

test("季度财报保持字段缺席，与默认新局完全一致；价格笼子与流通盘分配写入", { timeout: 10000 }, () => {
  const next = applyNewGameDrafts({ ...DEFAULT_SETUP, report_frequency: monthly }, { priceCageEnabled: false, floatAllocation: DEFAULT_SETUP.float_allocation, reportFrequency: "Quarterly" });
  assert.equal("report_frequency" in next, false);
  assert.equal(next.config.price_cage_enabled, false);
  assert.equal(DEFAULT_SETUP.config.price_cage_enabled, true);
});

test("月度财报写入完整排期；未选排期的草稿显式拒绝", { timeout: 10000 }, () => {
  const next = applyNewGameDrafts(DEFAULT_SETUP, { priceCageEnabled: true, floatAllocation: DEFAULT_SETUP.float_allocation, reportFrequency: monthly });
  assert.deepEqual(next.report_frequency, monthly);
  assert.throws(() => applyNewGameDrafts(DEFAULT_SETUP, { priceCageEnabled: true, floatAllocation: DEFAULT_SETUP.float_allocation, reportFrequency: "Monthly" }), /月报排期/);
});

test("现有局缺席财报频率时草稿为季度", { timeout: 10000 }, () => {
  assert.equal(reportFrequencyDraftOf(DEFAULT_SETUP), "Quarterly");
  assert.deepEqual(reportFrequencyDraftOf({ ...DEFAULT_SETUP, report_frequency: monthly }), monthly);
});
