// @vitest-environment jsdom
import { fireEvent, render, cleanup } from "@testing-library/react";
import assert from "node:assert/strict";
import { ReportFrequencyInput } from "./ReportFrequencyInput.tsx";
import { afterEach, test } from "vitest";
import React from "react";
import { monthlyDraft, reportFrequency } from "./report-frequency.ts";
import type { ReportFrequencyDraft } from "./ReportFrequencyInput.tsx";

function mount(initial: ReportFrequencyDraft = "Quarterly") {
  let value = initial;
  const writes: ReportFrequencyDraft[] = [];
  const element = () => React.createElement(ReportFrequencyInput, {
    value, onChange(next) { value = next; writes.push(next); },
  });
  const view = render(element());
  const field = (label: string) => view.getByLabelText(label) as HTMLInputElement | HTMLSelectElement;
  return {
    writes, value: () => value, field,
    markup: () => view.container.innerHTML,
    enter(label: string, raw: string) {
      fireEvent.change(field(label), { target: { value: raw } });
      view.rerender(element());
    },
    replace(next: ReportFrequencyDraft) { value = next; view.rerender(element()); },
  };
}

const preset = (name: "FirstDayEvening" | "TenthDayEvening"): ReportFrequencyDraft => ({ Monthly: { schedule: { Preset: { preset: name, delay: "None" } } } });

afterEach(cleanup);

test("Monthly 未明确排期仅回写不可创建草稿，Quarterly 与法定披露边界可见", { timeout: 10000 }, () => {
  const ui = mount();
  assert.equal(ui.field("财报公开频率").value, "Quarterly");
  ui.enter("财报公开频率", "Monthly");
  assert.equal(ui.value(), "Monthly");
  assert.equal(ui.field("月报排期").value, "");
  assert.match(ui.markup(), /请明确选择月报排期后再创建新局/);
  assert.match(ui.markup(), /额外游戏报告.*不替代法定年报、中报和季度报告/);
  assert.match(ui.markup(), /税务核算仍按年度/);
  ui.enter("月报排期", "Custom");
  ui.enter("月报次月日期", "1");
  assert.equal(ui.value(), "Monthly", "缺失时间仍不可创建");
  ui.enter("财报公开频率", "Quarterly");
  assert.equal(ui.value(), "Quarterly");
  assert.doesNotMatch(ui.markup(), /aria-label="月报排期"/);
});

test("两个 Preset、None 和 Uniform 1..31 真实回写引擎契约", { timeout: 10000 }, () => {
  const ui = mount("Monthly");
  for (const name of ["FirstDayEvening", "TenthDayEvening"] as const) {
    ui.enter("月报排期", name); assert.deepEqual(ui.value(), preset(name));
    for (const maximum of [1, 31]) {
      ui.enter("月报随机延迟", String(maximum));
      assert.deepEqual(ui.value(), { Monthly: { schedule: { Preset: { preset: name, delay: { Uniform: { max_days: maximum } } } } } });
    }
    ui.enter("月报随机延迟", "0"); assert.deepEqual(ui.value(), preset(name));
  }
});

test("Custom 的两端日与秒数保持精确，非法输入不截断且显式报错", { timeout: 10000 }, () => {
  const ui = mount("Monthly");
  ui.enter("月报排期", "Custom"); ui.enter("月报次月日期", "1"); ui.enter("月报公开时间", "00:00:00");
  assert.deepEqual(ui.value(), { Monthly: { schedule: { Custom: { day: 1, second_of_day: 0, delay: "None" } } } });
  ui.enter("月报次月日期", "28"); ui.enter("月报公开时间", "23:59:59");
  assert.deepEqual(ui.value(), { Monthly: { schedule: { Custom: { day: 28, second_of_day: 86399, delay: "None" } } } });
  for (const raw of ["0", "29", "1.5", "1e1", "-1"]) {
    ui.enter("月报次月日期", raw); assert.equal(ui.value(), "Monthly");
    assert.equal(ui.field("月报次月日期").value, raw); assert.match(ui.markup(), /role="alert"/);
  }
  ui.enter("月报次月日期", "1");
  ui.enter("月报公开时间", "");
  assert.equal(ui.value(), "Monthly");
  ui.enter("月报公开时间", "12:34");
  assert.deepEqual(ui.value(), { Monthly: { schedule: { Custom: { day: 1, second_of_day: 45240, delay: "None" } } } });
  assert.doesNotMatch(ui.markup(), /role="alert"/);
});

test("延迟空值与非整数字符串不被 Number 强转为合法上限", { timeout: 10000 }, () => {
  for (const raw of ["", " ", "-1", "32", "1.5", "0x1", "1e1", "NaN"]) {
    assert.throws(() => monthlyDraft("FirstDayEvening", "", "", raw), /随机延迟/);
  }
  const ui = mount(preset("FirstDayEvening"));
  ui.enter("月报随机延迟", "31");
  assert.deepEqual(ui.value(), { Monthly: { schedule: { Preset: { preset: "FirstDayEvening", delay: { Uniform: { max_days: 31 } } } } } });
});

test("外部 Monthly 未选排期清空旧排期，其他外部 value 同步且不发回调", { timeout: 10000 }, () => {
  const ui = mount(preset("FirstDayEvening"));
  ui.replace("Monthly");
  assert.equal(ui.field("月报排期").value, "");
  assert.match(ui.markup(), /请明确选择月报排期/);
  ui.replace({ Monthly: { schedule: { Custom: { day: 28, second_of_day: 86399, delay: { Uniform: { max_days: 31 } } } } } });
  assert.equal(ui.field("月报排期").value, "Custom");
  assert.equal(ui.field("月报次月日期").value, "28");
  assert.equal(ui.field("月报公开时间").value, "23:59:59");
  assert.equal(ui.field("月报随机延迟").value, "31");
  ui.replace(preset("TenthDayEvening")); assert.equal(ui.field("月报排期").value, "TenthDayEvening");
  assert.deepEqual(ui.writes, []);
});

test("模式来回切换不恢复未确认的旧排期，未知选择显式拒绝", { timeout: 10000 }, () => {
  const ui = mount(preset("TenthDayEvening"));
  ui.enter("财报公开频率", "Quarterly"); ui.enter("财报公开频率", "Monthly");
  assert.equal(ui.value(), "Monthly"); assert.equal(ui.field("月报排期").value, "");
  assert.throws(() => monthlyDraft("UnknownPreset", "", "", "0"), /排期无效/);
  assert.throws(() => reportFrequency("Unknown"), /无效财报频率/);
});

test("浏览器原生控件会过滤的非法文本也不能作为合法排期", () => {
  assert.throws(() => monthlyDraft("Custom", "文字", "12:00", "0"), /月报日期/);
  for (const raw of ["24:00:00", "23:60:00", "23:59:60", "12:00:01.1", "文字"]) {
    assert.throws(() => monthlyDraft("Custom", "1", raw, "0"), /月报时间/);
  }
});
