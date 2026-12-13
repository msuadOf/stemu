// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import assert from "node:assert/strict";
import { MechanismSwitchesInput } from "./MechanismSwitchesInput.tsx";
import { afterEach, test } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

afterEach(cleanup);

test("配股与回购开关独立回调，受控 bool 可来回切换", { timeout: 10000 }, () => {
  let rights = false; let repurchase = false;
  const writes: [string, boolean][] = [];
  const element = () => React.createElement(MechanismSwitchesInput, {
    rightsOfferingEnabled: rights, issuerRepurchaseEnabled: repurchase,
    onRightsOfferingChange: value => { rights = value; writes.push(["rights", value]); },
    onIssuerRepurchaseChange: value => { repurchase = value; writes.push(["repurchase", value]); },
  });
  const view = render(element());
  const rightsInput = view.getByRole("checkbox", { name: /启用配股/ });
  const repurchaseInput = view.getByRole("checkbox", { name: /启用发行人回购/ });
  assert.ok(rightsInput instanceof HTMLInputElement && repurchaseInput instanceof HTMLInputElement);
  assert.deepEqual([rightsInput.checked, repurchaseInput.checked], [false, false]);
  for (const [input, expected] of [[rightsInput, [true, false]], [repurchaseInput, [true, true]],
    [rightsInput, [false, true]], [repurchaseInput, [false, false]]] as const) {
    fireEvent.click(input);
    view.rerender(element());
    assert.deepEqual([rightsInput.checked, repurchaseInput.checked], expected);
  }
  assert.deepEqual(writes, [["rights", true], ["repurchase", true], ["rights", false], ["repurchase", false]]);
});
test("默认关闭及同局不可切可见，FullByDefault 如实解释本人现金与弃配", { timeout: 10000 }, () => {
  const tree = React.createElement(MechanismSwitchesInput, { rightsOfferingEnabled: false, issuerRepurchaseEnabled: false, onRightsOfferingChange: () => {}, onIssuerRepurchaseChange: () => {} });
  const markup = renderToStaticMarkup(tree);
  assert.match(markup, /默认关闭/); assert.match(markup, /开局后不可修改/);
  assert.match(markup, /FullByDefault/); assert.match(markup, /本人真实现金/); assert.match(markup, /不足部分.*放弃.*记录/);
  assert.doesNotMatch(markup, /<(select|option)\b/, "不提供未实现策略提交入口");
});
