import assert from "node:assert/strict";
import { test } from "vitest";
import { NEW_GAME_FEATURE_KEYS, parseNewGameFeatureSupport, undeclaredNewGameFeatures, unsupportedReason } from "./new-game-features.ts";

const declared = () => ({
  ...Object.fromEntries(NEW_GAME_FEATURE_KEYS.map(key => [key, { status: "supported" }])),
  rights_offering: { status: "unsupported", reason: "配股结算尚未接通" },
});

test("严格解析宿主声明，不支持项保留原因", { timeout: 10000 }, () => {
  const parsed = parseNewGameFeatureSupport(declared());
  assert.equal(unsupportedReason(parsed, "rights_offering"), "配股结算尚未接通");
  assert.equal(unsupportedReason(parsed, "company_system_simple"), null);
});

test("缺键、多键、未知状态或空原因显式失败", { timeout: 10000 }, () => {
  const missing: Record<string, unknown> = declared(); delete missing.monthly_reports;
  assert.throws(() => parseNewGameFeatureSupport(missing), /字段不符合契约/);
  assert.throws(() => parseNewGameFeatureSupport({ ...declared(), extra: { status: "supported" } }), /字段不符合契约/);
  assert.throws(() => parseNewGameFeatureSupport({ ...declared(), issuer_repurchase: { status: "maybe" } }), /issuer_repurchase/);
  assert.throws(() => parseNewGameFeatureSupport({ ...declared(), issuer_repurchase: { status: "unsupported", reason: " " } }), /issuer_repurchase/);
  assert.throws(() => parseNewGameFeatureSupport(null), /必须是对象/);
});

test("宿主未声明时全部禁用并说明原因", { timeout: 10000 }, () => {
  const features = undeclaredNewGameFeatures("当前宿主未声明");
  assert.ok(NEW_GAME_FEATURE_KEYS.every(key => unsupportedReason(features, key) === "当前宿主未声明"));
});
