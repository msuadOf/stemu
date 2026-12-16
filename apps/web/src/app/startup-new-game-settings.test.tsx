// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { AppRoot, type AppRootShellProps } from "./AppRoot.tsx";
import { StartupScreen } from "./StartupScreen.tsx";

afterEach(cleanup);

test("启动页配置起始日期与公司系统后，直接以该配置启动新局；非法日期显式拦截", { timeout: 10000 }, () => {
  const launched: AppRootShellProps["sessionSetup"][] = [];
  const view = render(
    <AppRoot
      renderShell={(props) => {
        launched.push(props.sessionSetup);
        return <div data-testid="launched-shell">{props.sessionSetup.start_date}</div>;
      }}
      createCredentialStore={() => {
        throw new Error("本地测试不应访问远程凭据存储");
      }}
      startup={{
        selectTarget: () => ({ kind: "wasm" }),
      }}
    />,
  );

  const dateInput = view.getByLabelText(/模拟起始日期/);
  fireEvent.change(dateInput, { target: { value: "2030-02-30" } });
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  assert.equal(launched.length, 0, "非法起始日期不得启动游戏");
  assert.ok(view.getAllByRole("alert").some((node) => /模拟起始日期不是有效公历日/.test(node.textContent ?? "")));

  fireEvent.change(dateInput, { target: { value: "2031-01-01" } });
  const advanced = view.container.querySelector("details.new-game-advanced summary")!;
  fireEvent.click(advanced);
  fireEvent.click(view.getByRole("switch", { name: /启用公司系统/ }));
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));

  assert.equal(launched.length, 1);
  assert.equal(launched[0].start_date, "2031-01-01");
  assert.ok(launched[0].company_system !== undefined, "启动页开启的公司系统应直接写入新局配置");
});

test("启动页可一键切换零税费或自定义佣金与卖出印花税，非法费率显式拦截", { timeout: 10000 }, () => {
  const launched: AppRootShellProps["sessionSetup"][] = [];
  const view = render(
    <AppRoot
      renderShell={(props) => {
        launched.push(props.sessionSetup);
        return <div data-testid="launched-shell">ok</div>;
      }}
      createCredentialStore={() => {
        throw new Error("本地测试不应访问远程凭据存储");
      }}
      startup={{
        selectTarget: () => ({ kind: "wasm" }),
      }}
    />,
  );

  // 先测试非法费率拦截
  fireEvent.change(view.getByLabelText("佣金费率百分比"), { target: { value: "-1" } });
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  assert.equal(launched.length, 0, "非法佣金率不得启动游戏");
  assert.ok(view.getAllByRole("alert").some((node) => /交易佣金率必须为非负数字/.test(node.textContent ?? "")));

  // 一键切换零税费（不抽血）并启动
  fireEvent.click(view.getByRole("button", { name: "零税费（不抽血）" }));
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  assert.equal(launched.length, 1);
  assert.equal(launched[0].config.commission_rate, 0);
  assert.equal(launched[0].config.commission_min, "0");
  assert.equal(launched[0].config.stamp_tax_rate, 0);
});

test("存在本地存档时，默认继续游戏界面保持清爽，点击开始新游戏后才展开新游戏设置", { timeout: 10000 }, async () => {
  const view = render(
    <StartupScreen
      archive={{ has: async () => true, remove: async () => {} }}
      mode="local"
      remoteAddress=""
      error={null}
      developmentHint={false}
      onModeChange={() => {}}
      onAddressChange={() => {}}
      onStart={() => {}}
      newGameSettings={<section aria-label="新游戏设置"><p>测试新游戏设置内容</p></section>}
    />,
  );

  await waitFor(() => {
    assert.ok(view.getByRole("button", { name: "继续游戏" }));
  });
  assert.equal(view.queryByRole("region", { name: "新游戏设置" }), null, "继续旧档时不应展示新游戏设置");

  fireEvent.click(view.getByRole("button", { name: "开始新游戏" }));
  assert.ok(view.getByRole("region", { name: "新游戏设置" }), "点击开始新游戏后应展示新游戏设置");
  assert.ok(view.getByRole("button", { name: "确认新开局" }));
});
