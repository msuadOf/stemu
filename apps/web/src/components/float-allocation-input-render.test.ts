import assert from "node:assert/strict";
import { FloatAllocationInput } from "./FloatAllocationInput.tsx";
import { test } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { DEFAULT_SETUP } from "../config/defaults.ts";

test("新局流通盘设置显示类间比例与两种类内策略", () => {
  const markup = renderToStaticMarkup(
    createElement(FloatAllocationInput, { value: DEFAULT_SETUP.float_allocation, onChange() {} }),
  );

  assert.match(markup, /类别间分配方式/);
  assert.match(markup, /类别内分配方式/);
  assert.match(markup, /散户类别占比百分数/);
  assert.match(markup, /value="45"/);
  assert.match(markup, /value="53"/);
  assert.match(markup, /value="2"/);
  assert.match(markup, /等比例分配/);
  assert.match(markup, /随机分配/);
});
