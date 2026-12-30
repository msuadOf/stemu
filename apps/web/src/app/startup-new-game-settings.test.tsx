// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { SetupResolveError, type SetupSchemaClient } from "../host/setup-schema-client.ts";
import type { SetupSchema } from "../types/generated/SetupSchema.ts";
import { AppRoot, type AppRootShellProps } from "./AppRoot.tsx";
import { StartupScreen } from "./StartupScreen.tsx";

afterEach(cleanup);

function makeBackendMockClient(startDate = "2030-01-01"): SetupSchemaClient {
  const schema: SetupSchema = {
    schema_version: 1,
    title: "新游戏设置",
    description: "由后端下发",
    groups: [
      {
        id: "basic",
        title: "基础开局设置",
        collapsible: false,
        default_collapsed: false,
        presets: [],
        fields: [
          {
            id: "start_date",
            label: "模拟起始日期",
            widget: { kind: "date", min: "2000-01-01", max: "2099-12-31" },
            default_value: { type: "string", value: startDate },
          },
        ],
      },
      {
        id: "trading_fees",
        title: "交易税费",
        collapsible: true,
        default_collapsed: false,
        presets: [
          {
            id: "zero-fees",
            label: "零税费（不抽血）",
            values: {
              "fees.commission_enabled": { type: "bool", value: false },
              "fees.commission_rate_pct": { type: "number", value: 0 },
              "fees.stamp_tax_enabled": { type: "bool", value: false },
            },
          },
        ],
        fields: [
          {
            id: "fees.commission_enabled",
            label: "收取交易佣金（双向）",
            widget: { kind: "toggle" },
            default_value: { type: "bool", value: true },
          },
          {
            id: "fees.commission_rate_pct",
            label: "交易佣金率",
            widget: { kind: "number", min: 0, max: 10, step: 0.005, unit: "%" },
            default_value: { type: "number", value: 0.025 },
            visible_when: {
              op: "equals",
              field_id: "fees.commission_enabled",
              value: { type: "bool", value: true },
            },
          },
          {
            id: "fees.stamp_tax_enabled",
            label: "收取卖出印花税",
            widget: { kind: "toggle" },
            default_value: { type: "bool", value: true },
          },
        ],
      },
    ],
  };

  return {
    async fetchSchema() {
      return schema;
    },
    async resolveSetup(baseSetup, values) {
      const dateVal = values["start_date"];
      const dateStr = dateVal?.type === "string" ? dateVal.value : "";
      if (dateStr === "" || dateStr === "2030-02-30") {
        throw new SetupResolveError("模拟起始日期不是有效公历日", {
          start_date: "模拟起始日期不是有效公历日",
        });
      }
      const commEnabled = values["fees.commission_enabled"]?.type === "bool" && values["fees.commission_enabled"].value;
      const commRatePct = values["fees.commission_rate_pct"]?.type === "number" ? values["fees.commission_rate_pct"].value : 0;
      if (commEnabled && (!Number.isFinite(commRatePct) || commRatePct < 0)) {
        throw new SetupResolveError("交易佣金率必须在 0% 到 10% 之间", {
          "fees.commission_rate_pct": "交易佣金率必须在 0% 到 10% 之间",
        });
      }
      const stampEnabled = values["fees.stamp_tax_enabled"]?.type === "bool" && values["fees.stamp_tax_enabled"].value;
      return {
        ...baseSetup,
        start_date: dateStr,
        config: {
          ...baseSetup.config,
          commission_rate: commEnabled ? commRatePct / 100 : 0,
          commission_min: commEnabled ? baseSetup.config.commission_min : "0",
          stamp_tax_rate: stampEnabled ? baseSetup.config.stamp_tax_rate : 0,
        },
      };
    },
  };
}

test("启动页从后端拉取 Schema 渲染，非法输入由后端字段级拦截，合法配置直接启动新局", { timeout: 10000 }, async () => {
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
        setupSchemaClient: makeBackendMockClient(),
      }}
    />,
  );

  const dateInput = await view.findByLabelText(/模拟起始日期/);
  fireEvent.change(dateInput, { target: { value: "2030-02-30" } });
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  await waitFor(() => {
    assert.ok(view.getAllByRole("alert").some((node) => /模拟起始日期不是有效公历日/.test(node.textContent ?? "")));
  });
  assert.equal(launched.length, 0, "非法起始日期不得启动游戏");

  fireEvent.change(dateInput, { target: { value: "2031-01-01" } });
  fireEvent.click(view.getByRole("button", { name: "零税费（不抽血）" }));
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));

  await waitFor(() => {
    assert.equal(launched.length, 1);
  });
  assert.equal(launched[0].start_date, "2031-01-01");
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

test("本地新局默认快速初始化，可选同局全量预模拟", { timeout: 10000 }, async () => {
  const view = render(<AppRoot
    renderShell={props => <div data-testid="days">{props.preSimulationDays}</div>}
    createCredentialStore={() => { throw new Error("本地测试不访问远程凭据"); }}
    startup={{ selectTarget: () => ({ kind: "wasm" }), setupSchemaClient: makeBackendMockClient() }} />);
  await view.findByLabelText(/模拟起始日期/);
  assert.equal(view.getByRole("radio", { name: /快速初始化/ }).getAttribute("checked"), "");
  fireEvent.click(view.getByRole("radio", { name: /全量初始化/ }));
  fireEvent.change(view.getByLabelText("预模拟交易日数"), { target: { value: "360" } });
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  assert.equal((await view.findByTestId("days")).textContent, "360");
});

test("已有存档时，切换初始化方式同步更新原档覆盖时点", { timeout: 10000 }, async () => {
  const view = render(<AppRoot
    renderShell={() => <div />}
    createCredentialStore={() => { throw new Error("本地测试不访问远程凭据"); }}
    startup={{ archive: { has: async () => true, remove: async () => {} },
      selectTarget: () => ({ kind: "wasm" }), setupSchemaClient: makeBackendMockClient() }} />);
  fireEvent.click(await view.findByRole("button", { name: "开始新游戏" }));
  assert.ok(view.getByText(/首次日终保存成功后/));
  fireEvent.click(view.getByRole("radio", { name: /全量初始化/ }));
  assert.equal(view.queryAllByText(/首次日终保存成功后/).length, 0);
  assert.ok(view.getByText(/全部预模拟交易日完成并提交成功后/));
  fireEvent.click(view.getByRole("radio", { name: /快速初始化/ }));
  assert.equal(view.queryAllByText(/全部预模拟交易日完成并提交成功后/).length, 0);
  assert.ok(view.getByText(/首次日终保存成功后/));
});

test("本地首屏只读预览基础配置，后端返回后以 Schema 的实际日期为准", async () => {
  const backend = makeBackendMockClient("2032-04-01");
  const view = render(<AppRoot
    renderShell={() => <div />}
    createCredentialStore={() => { throw new Error("本地测试不访问远程凭据"); }}
    startup={{ selectTarget: () => ({ kind: "wasm" }), setupSchemaClient: backend }}
  />);
  const preview = view.getByRole("group", { name: "本地基础配置预览" });
  assert.match(preview.textContent!, /模拟起始日期：2030-01-01/);
  assert.match(preview.textContent!, /高级设置 · 季度财报（默认） · 公司系统关闭（默认）/);
  assert.equal(preview.querySelector("input, button, select"), null);
  const date = await view.findByLabelText(/模拟起始日期/);
  assert.ok(date instanceof HTMLInputElement);
  assert.equal(date.value, "2032-04-01");
  assert.equal(view.queryByRole("group", { name: "本地基础配置预览" }), null);
});

test("新局默认 Real，Simple 显式锁定冲突项，切回可恢复，实际提交使用双账户", async () => {
  const backend = makeBackendMockClient();
  const schema = await backend.fetchSchema();
  schema.groups[0].fields.push(
    { id: "float.hot_pct", label: "游资类别占比", widget: { kind: "number" }, default_value: { type: "number", value: 2 } },
    ...["etf.enabled", "etf.stabilization_enabled", "company.enabled"].map((id) => ({
      id, label: id, widget: { kind: "toggle" as const }, default_value: { type: "bool" as const, value: false },
    })),
  );
  const view = render(<AppRoot
    renderShell={({ sessionSetup }) => <output data-testid="setup">{JSON.stringify(sessionSetup)}</output>}
    createCredentialStore={() => { throw new Error("本地测试不访问远程凭据"); }}
    startup={{ selectTarget: () => ({ kind: "wasm" }), setupSchemaClient: {
      ...backend, async resolveSetup(base, values) {
        assert.deepEqual(values["float.hot_pct"], { type: "number", value: 0 });
        for (const id of ["etf.enabled", "etf.stabilization_enabled", "company.enabled"]) {
          assert.deepEqual(values[id], { type: "bool", value: false });
        }
        return backend.resolveSetup(base, values);
      },
    } }} />);
  const hot = await view.findByLabelText(/游资类别占比/) as HTMLInputElement;
  const real = view.getByRole("radio", { name: /Real.*拟真多角色/ }) as HTMLInputElement;
  const simple = view.getByRole("radio", { name: /Simple.*双账户做市与噪声/ });
  assert.equal(real.checked, true);
  fireEvent.change(hot, { target: { value: "8" } });
  const toggles = view.getAllByRole("switch").filter((e) => e.closest('[data-field-id^="etf."], [data-field-id="company.enabled"]')) as HTMLInputElement[];
  assert.equal(toggles.length, 3);
  for (const toggle of toggles) fireEvent.click(toggle);
  fireEvent.click(simple);
  assert.ok(view.getByText(/每只股票.*机构.*散户.*游资.*ETF.*平准基金.*公司系统/));
  assert.equal(hot.value, "0");
  assert.ok(hot.disabled && toggles.every((t) => t.disabled && !t.checked));
  fireEvent.click(real);
  assert.equal(hot.value, "8");
  assert.ok(!hot.disabled && toggles.every((t) => !t.disabled && t.checked));
  fireEvent.click(simple);
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  const setup = JSON.parse((await view.findByTestId("setup")).textContent!);
  assert.equal(setup.config.strategy_mode, "simple");
  assert.equal(setup.npcs.hot_count, 0);
  assert.equal(setup.npcs.inst_count, setup.stocks.length);
  assert.equal(setup.npcs.retail_count, setup.stocks.length);
});

test("宿主丢弃 Simple 时提示用户，不得按 Real 启动", async () => {
  const backend = makeBackendMockClient();
  const view = render(<AppRoot
    renderShell={() => <div data-testid="launched"/>}
    createCredentialStore={() => { throw new Error("本地测试不访问远程凭据"); }}
    startup={{ selectTarget: () => ({ kind: "wasm" }), setupSchemaClient: {
      ...backend, async resolveSetup(base) { return { ...base, config: { ...base.config, strategy_mode: undefined } }; },
    } }} />);
  fireEvent.click(await view.findByRole("radio", { name: /Simple.*双账户做市与噪声/ }));
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  assert.match((await view.findByRole("alert")).textContent!, /Simple/);
  assert.equal(view.queryByTestId("launched"), null);
});

test("切换宿主后新局表单重新默认 Real", async () => {
  const view = render(<AppRoot
    renderShell={() => <div />}
    createCredentialStore={() => { throw new Error("本地测试不访问远程凭据"); }}
    startup={{ selectTarget: () => ({ kind: "wasm" }), setupSchemaClient: makeBackendMockClient() }} />);
  fireEvent.click(await view.findByRole("radio", { name: /Simple.*双账户做市与噪声/ }));
  fireEvent.click(view.getByRole("radio", { name: "远程 Server" }));
  fireEvent.click(view.getByRole("radio", { name: "本地" }));
  const real = await view.findByRole("radio", { name: /Real.*拟真多角色/ }) as HTMLInputElement;
  assert.equal(real.checked, true);
});

test("Simple 按比例分配时零权重不能通过，修复后保留所选全量初始化", async () => {
  const backend = makeBackendMockClient();
  const schema = await backend.fetchSchema();
  schema.groups[0].fields.push(
    { id: "float.between_kinds", label: "类别间分配方式", widget: { kind: "text" },
      default_value: { type: "string", value: "Percentage" } },
    { id: "float.retail_pct", label: "散户类别占比", widget: { kind: "number" },
      default_value: { type: "number", value: 0 } },
    { id: "float.inst_pct", label: "机构类别占比", widget: { kind: "number" },
      default_value: { type: "number", value: 60 } },
  );
  const view = render(<AppRoot
    renderShell={({ sessionSetup, preSimulationDays }) =>
      <output data-testid="preview">{sessionSetup.config.strategy_mode} / {preSimulationDays}</output>}
    createCredentialStore={() => { throw new Error("本地测试不访问远程凭据"); }}
    startup={{ selectTarget: () => ({ kind: "wasm" }), setupSchemaClient: backend }} />);
  fireEvent.click(await view.findByRole("radio", { name: /Simple.*双账户做市与噪声/ }));
  fireEvent.click(view.getByRole("radio", { name: /全量初始化/ }));
  fireEvent.change(view.getByLabelText("预模拟交易日数"), { target: { value: "5" } });
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  assert.match((await view.findByRole("alert")).textContent!, /散户和机构权重都大于 0/);
  assert.equal(view.queryByTestId("preview"), null);
  fireEvent.change(view.getByLabelText("散户类别占比"), { target: { value: "40" } });
  fireEvent.click(view.getByRole("button", { name: "启动游戏" }));
  assert.equal((await view.findByTestId("preview")).textContent, "simple / 5");
});
