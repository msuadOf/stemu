// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { TaxModeInput } from "./TaxModeInput.tsx";

afterEach(cleanup);

const NOOP = () => {};

/** 三层税制（2026-10-08 决策）的新局选项面：三选一（默认简税）、
 * 比例输入仅在简税时出现、非法比例不写草稿。 */
test("三层税务模式选项默认勾选简税并展示比例输入", () => {
  const markup = renderToStaticMarkup(createElement(TaxModeInput, {
    value: "FlatWithholding",
    onChange: NOOP,
    flatWithholdingBp: 1000,
    onFlatWithholdingBpChange: NOOP,
  }));
  assert.match(markup, /简税（分红到账时按比例直接扣，默认）/);
  assert.match(markup, /大 A 方式（个人差别化计税）/);
  assert.match(markup, /不扣税（连印花税也免）/);
  assert.match(markup, /代扣比例/);
  assert.match(markup, /0.01%/);
  const flatChecked = markup.match(/value="FlatWithholding"[^>]*checked/m) ?? markup.match(/checked[^>]*value="FlatWithholding"/m);
  assert.notEqual(flatChecked, null, "简税默认勾选");
});

test("非简税模式不展示比例输入但保留三选一", () => {
  for (const mode of ["AShareIndividual", "Exempt"] as const) {
    const markup = renderToStaticMarkup(createElement(TaxModeInput, {
      value: mode,
      onChange: NOOP,
      flatWithholdingBp: 1000,
      onFlatWithholdingBpChange: NOOP,
    }));
    assert.doesNotMatch(markup, /代扣比例/);
    assert.match(markup, /简税（分红到账时按比例直接扣，默认）/);
  }
});

function mountRateInput(initialBp = 1000) {
  const writes: number[] = [];
  const modeWrites: string[] = [];
  let draftBp = initialBp;
  let mode: "FlatWithholding" | "AShareIndividual" | "Exempt" = "FlatWithholding";
  const element = () => createElement(TaxModeInput, {
    value: mode, onChange(next) { mode = next; modeWrites.push(next); },
    flatWithholdingBp: draftBp,
    onFlatWithholdingBpChange(bp) { writes.push(bp); draftBp = bp; },
  });
  const view = render(element());
  const input = () => view.getByLabelText("简税代扣比例（百分比）") as HTMLInputElement;
  return {
    writes, modeWrites, input, draftBp: () => draftBp, markup: () => view.container.innerHTML,
    replace(bp: number) { draftBp = bp; view.rerender(element()); },
    mode(next: string) {
      const radio = view.getAllByRole("radio").find(node => node.getAttribute("value") === next);
      assert.ok(radio);
      fireEvent.click(radio);
      view.rerender(element());
    },
    enter(raw: string) {
      fireEvent.input(input(), { target: { value: raw } });
      view.rerender(element());
    },
  };
}

test("负百分比输入不会因 bp 舍入被接受，保留草稿并显式提示", { timeout: 10000 }, () => {
  // 草稿设为舍入后的 0bp，确保错误提示不能仅靠「输入与草稿不同」触发。
  const ui = mountRateInput(0);
  for (const raw of ["-0.004", "-1", "-1e-1000"]) {
    ui.enter(raw);
    assert.deepEqual(ui.writes, [], `${raw}% 不应写入草稿`);
    assert.equal(ui.draftBp(), 0);
    assert.equal(ui.input().value, raw, "保留非法文本，不能静默归零");
    assert.equal(ui.input().getAttribute("aria-invalid"), "true");
    assert.match(ui.markup(), /role="alert".*已设比例仍为 0%/);
  }
});

test("略超 100% 的输入不会因 bp 舍入被接受，保留草稿并显式提示", { timeout: 10000 }, () => {
  const ui = mountRateInput(10000);
  for (const raw of ["100.004", "101", "100.00000000000000001"]) {
    ui.enter(raw);
    assert.deepEqual(ui.writes, [], `${raw}% 不应写入草稿`);
    assert.equal(ui.draftBp(), 10000);
    assert.equal(ui.input().value, raw);
    assert.equal(ui.input().getAttribute("aria-invalid"), "true");
    assert.match(ui.markup(), /role="alert".*已设比例仍为 100%/);
  }
});

test("合法百分比保持 1bp 舍入与边界，并可修正非法输入", { timeout: 10000 }, () => {
  const ui = mountRateInput();
  ui.enter("101");
  assert.equal(ui.input().getAttribute("aria-invalid"), "true");
  for (const [raw, bp] of [["1.005", 101], ["1e-2", 1], ["1e2", 10000], ["1e-1000", 0], ["0e1000", 0], ["1.015", 102], ["0", 0], ["0.004", 0], ["0.005", 1], ["10.125", 1013], ["99.996", 10000], ["100", 10000]] as const) {
    ui.enter(raw);
    assert.equal(ui.writes.at(-1), bp, `${raw}% 转为 ${bp}bp`);
    assert.equal(ui.draftBp(), bp);
    assert.equal(ui.input().getAttribute("aria-invalid"), "false");
    assert.doesNotMatch(ui.markup(), /role="alert"/);
  }
});


test("空白和非有限比例不写入，外部比例更新同步显示", { timeout: 10000 }, () => {
  const ui = mountRateInput();
  for (const raw of ["", " ", "NaN", "Infinity", "文字", "0x10", "0b10", "0o10"]) {
    ui.enter(raw);
    assert.deepEqual(ui.writes, []);
    assert.equal(ui.input().value, raw);
    assert.equal(ui.input().getAttribute("aria-invalid"), "true");
    assert.match(ui.markup(), /role="alert"/);
  }
  ui.replace(1234);
  assert.equal(ui.input().value, "12.34");
  assert.equal(ui.input().getAttribute("aria-invalid"), "false");
  assert.deepEqual(ui.writes, []);
});

test("模式单选转交父层，仅简税显示比例且税务边界可见", { timeout: 10000 }, () => {
  const ui = mountRateInput();
  ui.mode("AShareIndividual");
  assert.deepEqual(ui.modeWrites, ["AShareIndividual"]);
  assert.doesNotMatch(ui.markup(), /aria-label="简税代扣比例/);
  assert.match(ui.markup(), /机构.*计税未实现/);
  ui.mode("Exempt");
  assert.match(ui.markup(), /卖出印花税也免征/);
  assert.match(ui.markup(), /佣金.*过户费照付/);
  ui.mode("FlatWithholding");
  assert.equal(ui.input().value, "10");
  assert.deepEqual(ui.modeWrites, ["AShareIndividual", "Exempt", "FlatWithholding"]);
  assert.deepEqual(ui.writes, []);
});
