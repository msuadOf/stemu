// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ParValueInput, yuanTextToParCents } from "./ParValueInput.tsx";

afterEach(cleanup);

const NOOP = () => {};

test("面值输入展示默认草稿与失焦生效提示", () => {
  const markup = renderToStaticMarkup(createElement(ParValueInput, { value: "100", onChange: NOOP }));
  assert.match(markup, /每股面值/);
  assert.match(markup, /value="1\.00"/);
  assert.match(markup, /失焦或按 Enter 生效/);
  assert.match(markup, /面值 × 总股本/);
});

test("元文本换算保留规范分并拒绝非正/非法输入", () => {
  assert.equal(yuanTextToParCents("1"), "100");
  assert.equal(yuanTextToParCents("1.5"), "150");
  assert.equal(yuanTextToParCents("0.01"), "1");
  assert.equal(yuanTextToParCents(" 2 "), "200");
  assert.equal(yuanTextToParCents("0"), null);
  for (const invalid of ["", "0.001", "1.25.5", "-1", "abc", "1,5", "０.５"]) {
    assert.equal(yuanTextToParCents(invalid), null, `${JSON.stringify(invalid)} 必须被拒绝`);
  }
});

function mountParValue() {
  const writes: string[] = [];
  let value = "100";
  const element = () => createElement(ParValueInput, {
    value, onChange(next) { value = next; writes.push(next); },
  });
  const view = render(element());
  const input = () => view.getByLabelText("每股面值（元）") as HTMLInputElement;
  return {
    writes, input, value: () => value, markup: () => view.container.innerHTML,
    enter(raw: string) { fireEvent.input(input(), { target: { value: raw } }); },
    blur() { fireEvent.blur(input()); view.rerender(element()); },
    key(key: string) { fireEvent.keyDown(input(), { key }); view.rerender(element()); },
    replace(next: string) { value = next; view.rerender(element()); },
  };
}

test("面值逐次编辑不提交，失焦或 Enter 才写入精确分金额", { timeout: 10000 }, () => {
  const ui = mountParValue();
  ui.enter("1");
  ui.enter("15.23");
  assert.deepEqual(ui.writes, []);
  assert.equal(ui.value(), "100");
  assert.match(ui.markup(), /尚未生效/);
  ui.key("Escape");
  assert.deepEqual(ui.writes, []);
  ui.blur();
  assert.deepEqual(ui.writes, ["1523"]);
  ui.enter("90071992547409.93");
  ui.key("Enter");
  assert.deepEqual(ui.writes, ["1523", "9007199254740993"]);
  assert.equal(ui.input().value, "90071992547409.93");
  ui.blur();
  assert.equal(ui.writes.length, 2, "Enter 后失焦不重复提交");
});

test("面值非法编辑在失焦和 Enter 后均保留原文并持续显错", { timeout: 10000 }, () => {
  const ui = mountParValue();
  for (const raw of ["", "0", "0.00", "-1", "0.001", "1e2", "０.５", "92233720368547758.08"]) {
    ui.enter(raw);
    assert.equal(ui.input().getAttribute("aria-invalid"), "true", `${raw} 应明确标错`);
    for (const submit of [ui.blur, () => ui.key("Enter")]) {
      submit();
      assert.equal(ui.input().value, raw, "不得回填旧值隐藏错误");
      assert.equal(ui.input().getAttribute("aria-invalid"), "true");
      assert.match(ui.markup(), /role="alert".*当前面值输入无效/);
      assert.match(ui.markup(), /已设面值仍为 1.00 元/);
      assert.equal(ui.value(), "100");
      assert.deepEqual(ui.writes, []);
    }
  }
  ui.enter("0.01");
  ui.blur();
  assert.deepEqual(ui.writes, ["1"]);
  assert.doesNotMatch(ui.markup(), /role="alert"/);
});

test("面值上限精确提交，外部值变化同步输入且不反向提交", { timeout: 10000 }, () => {
  const ui = mountParValue();
  ui.enter("92233720368547758.07");
  ui.blur();
  assert.deepEqual(ui.writes, ["9223372036854775807"]);
  ui.enter("非法文本");
  ui.replace("123");
  assert.equal(ui.input().value, "1.23");
  assert.doesNotMatch(ui.markup(), /role="alert"/);
  assert.deepEqual(ui.writes, ["9223372036854775807"]);
});
