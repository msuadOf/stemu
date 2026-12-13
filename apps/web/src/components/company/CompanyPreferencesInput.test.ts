// @vitest-environment jsdom
import { fireEvent, render, cleanup } from "@testing-library/react";
import assert from "node:assert/strict";
import * as module from "./CompanyPreferencesInput.tsx";
import { afterEach, test } from "vitest";
import { createElement } from "react";
import type { SimpleCompanyPreferences } from "../../types/generated/SimpleCompanyPreferences.ts";

function mount(company: number, initial: SimpleCompanyPreferences, onApply: (company: number, prefs: SimpleCompanyPreferences) => void) {
  const element = (preferences: SimpleCompanyPreferences) => createElement(module.CompanyPreferencesInput, {
    companies: [{ company, preferences } as module.CompanyPreferencesCompany], onApply,
  });
  const view = render(element(initial));
  return {
    find: (label: string) => view.getByLabelText(label) as HTMLInputElement,
    toggle: (stock: boolean) => view.getByRole("checkbox", { name: stock ? /启用送转/ : /启用现金/ }) as HTMLInputElement,
    change: (label: string, value: string) => fireEvent.change(view.getByLabelText(label), { target: { value } }),
    update: (preferences: SimpleCompanyPreferences) => view.rerender(element(preferences)),
    ...view,
  };
}

const preference = { cash_dividend: { target_payout_bp: 3000, min_distributable_profit: "100000000", cycles_between_proposals: 1 }, stock_distribution: null };

afterEach(cleanup);

test("Money 门槛精确保留 i64 上界并显式拒绝越界", () => {
  assert.equal(module.cashPreferenceFromFields("3000", "92233720368547758.07", "1").ok, true);
  const result = module.cashPreferenceFromFields("3000", "92233720368547758.08", "1");
  assert.equal(result.ok, false);
  assert.equal(module.stockPreferenceFromFields("92233720368547758.08", "1", "1", "1").ok, false);
});

test("真实事件保留非法 raw 文本、显示错误、不回写，再修正时以数值 company 回调", () => {
  const applied: unknown[] = [];
  const ui = mount(17, preference, (...args) => applied.push(args));

  ui.change("目标派息比例（基点）", "bad");
  assert.equal(ui.find("目标派息比例（基点）").value, "bad");
  assert.equal(applied.length, 0);
  assert.ok(ui.getByRole("alert"));
  ui.change("目标派息比例（基点）", "4500");
  assert.deepEqual(applied, [[17, { ...preference, cash_dividend: { ...preference.cash_dividend, target_payout_bp: 4500 } }]]);
  assert.equal(ui.queryAllByRole("alert").length, 0);
});

test("送转非法 raw 与 Money 上限保持可见，修正前不回写，外部有效回填重置字段", () => {
  const applied: unknown[] = [];
  const preferences = { ...preference, stock_distribution: { min_distributable_profit: "100", shares_per_existing_share_micros: 1, max_cumulative_expansion_micros: 1, cycles_between_proposals: 1 } };
  const ui = mount(9, preferences, (...args) => applied.push(args));

  ui.change("触发门槛（元）", "92233720368547758.08");
  assert.equal(ui.find("触发门槛（元）").value, "92233720368547758.08");
  assert.equal(applied.length, 0);
  assert.ok(ui.getByRole("alert"));
  ui.change("触发门槛（元）", "90071992547409.93");
  assert.equal(applied.length, 1);
  assert.deepEqual(applied[0], [9, { ...preferences, stock_distribution: { ...preferences.stock_distribution, min_distributable_profit: "9007199254740993" } }]);
  ui.update({ ...preferences, stock_distribution: { ...preferences.stock_distribution, min_distributable_profit: "200" } });
  assert.equal(ui.find("触发门槛（元）").value, "2.00");
});

test("字段边界拒绝小数 bp、零间隔和过大送转比例，不钳制", () => {
  for (const fields of [["1.1", "1", "1"], ["0", "1", "1"], ["10001", "1", "1"], ["1", "1", "0"], ["1", "1", "65536"]]) assert.equal(module.cashPreferenceFromFields(...fields as [string, string, string]).ok, false);
  for (const fields of [["1", "10000001", "1", "1"], ["1", "1", "1000000001", "1"], ["0", "1", "1", "1"]]) assert.equal(module.stockPreferenceFromFields(...fields as [string, string, string, string]).ok, false);
});

test("未配置送转启用为空 raw，半填不回写；取消为未配置", () => {
  const applied: unknown[] = [];
  const ui = mount(17, preference, (...args) => applied.push(args));

  fireEvent.click(ui.toggle(true));
  assert.equal(applied.length, 0);

  assert.equal(ui.find("触发门槛（元）").value, "");
  ui.change("触发门槛（元）", "100");
  assert.equal(applied.length, 0);
  assert.ok(ui.getByRole("alert"));
  fireEvent.click(ui.toggle(true));
  assert.equal(ui.queryAllByLabelText("触发门槛（元）").length, 0);
  assert.equal(ui.toggle(true).checked, false);
});

test("外部配置更新时保留未完成 raw 并明确提示，不静默丢编辑", () => {
  const ui = mount(17, preference, () => {});

  ui.change("目标派息比例（基点）", "unfinished");
  ui.update({ ...preference, cash_dividend: { ...preference.cash_dividend, target_payout_bp: 5000 } });
  assert.equal(ui.find("目标派息比例（基点）").value, "unfinished");
  assert.match(ui.getByRole("alert").textContent, /外部配置已更新/);
});

test("外部关闭送转/现金配置保留非法raw与冲突提示，显式取消才丢弃", () => {
  for (const [stock, field, label] of [[true, "stock_distribution", "触发门槛（元）"], [false, "cash_dividend", "目标派息比例（基点）"]] as const) {
    const preferences = { ...preference, stock_distribution: { min_distributable_profit: "100", shares_per_existing_share_micros: 1, max_cumulative_expansion_micros: 1, cycles_between_proposals: 1 } };
    const ui = mount(17, preferences, () => { assert.fail("非法raw和取消本地冲突不应回写"); });

    ui.change(label, "unfinished");
    ui.update({ ...preferences, [field]: null });
    assert.equal(ui.find(label).value, "unfinished");
    assert.match(ui.getByRole("alert").textContent, /外部配置已更新/);

    fireEvent.click(ui.toggle(stock));
    assert.equal(ui.queryByLabelText(label), null);
    assert.equal(ui.queryAllByRole("alert").length, 0);
    ui.unmount();
  }
});

test("取消现金/送转的回调失败显式报错，保持原启用状态和raw", () => {
  for (const stock of [true, false]) {
    const preferences = { ...preference, stock_distribution: { min_distributable_profit: "100", shares_per_existing_share_micros: 1, max_cumulative_expansion_micros: 1, cycles_between_proposals: 1 } };
    const ui = mount(17, preferences, () => { throw new Error("保存失败：保留原配置"); });

    assert.doesNotThrow(() => fireEvent.click(ui.toggle(stock)));
    assert.equal(ui.toggle(stock).checked, true);
    assert.match(ui.getByRole("alert").textContent, /保存失败/);
    ui.unmount();
  }
});

test("现金由null启用遭父级拒绝时显错且仍未启用", () => {
  const preferences = { cash_dividend: null, stock_distribution: null };
  const ui = mount(17, preferences, () => { throw new Error("父级拒绝写入"); });

  assert.doesNotThrow(() => fireEvent.click(ui.toggle(false)));
  assert.equal(ui.toggle(false).checked, false);
  assert.match(ui.getByRole("alert").textContent, /父级拒绝写入/);
});

test("送转空raw完成全部字段后仅回写一次显式值", () => {
  const applied: unknown[] = [];
  const ui = mount(17, preference, (...args) => applied.push(args));

  fireEvent.click(ui.toggle(true));
  for (const [index, [label, value]] of [["触发门槛（元）", "12.34"], ["每股送转比例（百万分之一股/股）", "123"], ["累计股本扩张上限（百万分比）", "456"], ["送转提案最小间隔（结算周期数）", "7"]].entries()) {

    ui.change(label, value);
    assert.equal(applied.length, index === 3 ? 1 : 0);
  }
  assert.deepEqual(applied, [[17, { ...preference, stock_distribution: { min_distributable_profit: "1234", shares_per_existing_share_micros: 123, max_cumulative_expansion_micros: 456, cycles_between_proposals: 7 } }]]);
});
