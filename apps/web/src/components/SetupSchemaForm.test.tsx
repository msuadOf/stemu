// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { useState } from "react";
import type { SetupFieldValue } from "../types/generated/SetupFieldValue.ts";
import type { SetupSchema } from "../types/generated/SetupSchema.ts";
import { defaultValuesFromSchema } from "./setup-schema-eval.ts";
import { SetupSchemaForm } from "./SetupSchemaForm.tsx";

afterEach(cleanup);

function makeTestSchema(): SetupSchema {
  return {
    schema_version: 1,
    title: "新游戏设置",
    description: "完全由后端 Schema 驱动",
    groups: [
      {
        id: "dynamic",
        title: "动态扩展能力演示",
        description: "覆盖开关、单选、多选、填空、数值、日期、条件显隐与预设",
        collapsible: false,
        default_collapsed: false,
        presets: [
          {
            id: "fast",
            label: "快捷预设A",
            values: {
              "demo.enabled": { type: "bool", value: true },
              "demo.mode": { type: "string", value: "custom" },
              "demo.custom_note": { type: "string", value: "预设填空值" },
            },
          },
        ],
        fields: [
          {
            id: "demo.enabled",
            label: "启用扩展功能",
            widget: { kind: "toggle" },
            default_value: { type: "bool", value: false },
          },
          {
            id: "demo.mode",
            label: "策略模式",
            widget: {
              kind: "segmented",
              options: [
                { value: "standard", label: "标准" },
                { value: "custom", label: "自定义" },
              ],
            },
            default_value: { type: "string", value: "standard" },
            visible_when: {
              op: "equals",
              field_id: "demo.enabled",
              value: { type: "bool", value: true },
            },
          },
          {
            id: "demo.sectors",
            label: "允许板块（多选）",
            widget: {
              kind: "multi_select",
              options: [
                { value: "main", label: "沪深主板" },
                { value: "chinext", label: "创业板" },
                { value: "star", label: "科创板", disabled_reason: "暂未开放" },
              ],
              max_selected: 2,
            },
            default_value: { type: "string_list", value: ["main"] },
          },
          {
            id: "demo.custom_note",
            label: "自定义备注（填空）",
            widget: { kind: "text", placeholder: "输入备注", max_length: 32 },
            default_value: { type: "string", value: "" },
            visible_when: {
              op: "all",
              conditions: [
                { op: "equals", field_id: "demo.enabled", value: { type: "bool", value: true } },
                { op: "equals", field_id: "demo.mode", value: { type: "string", value: "custom" } },
              ],
            },
          },
          {
            id: "demo.locked_rate",
            label: "条件锁定费率",
            widget: { kind: "number", min: 0, max: 10, step: 0.01, unit: "%" },
            default_value: { type: "number", value: 0.05 },
            disabled_when: {
              condition: {
                op: "equals",
                field_id: "demo.enabled",
                value: { type: "bool", value: true },
              },
              reason: "开启扩展功能时该费率已锁定",
            },
          },
          {
            id: "demo.notice",
            label: "提示",
            widget: { kind: "notice", tone: "warning", text: "这是一条后端下发的提示" },
          },
          {
            id: "demo.table",
            label: "后端下发基准表",
            widget: {
              kind: "info_table",
              columns: ["代码", "基准"],
              rows: [["600101", "60.0"]],
            },
          },
        ],
      },
    ],
  };
}

function StatefulHarness({
  schema,
  fieldErrors,
  onSnapshot,
}: {
  schema: SetupSchema;
  fieldErrors?: Record<string, string>;
  onSnapshot: (values: Record<string, SetupFieldValue>) => void;
}) {
  const [values, setValues] = useState<Record<string, SetupFieldValue>>(() =>
    defaultValuesFromSchema(schema),
  );
  onSnapshot(values);
  return (
    <SetupSchemaForm
      schema={schema}
      values={values}
      fieldErrors={fieldErrors}
      onChange={(fieldId, value) => setValues((prev) => ({ ...prev, [fieldId]: value }))}
      onApplyPreset={(patch) =>
        setValues((prev) => {
          const next = { ...prev };
          for (const [k, v] of Object.entries(patch)) {
            if (v !== undefined) next[k] = v;
          }
          return next;
        })
      }
    />
  );
}

test("通用渲染器按后端 Schema 渲染条件显隐、多选、填空、条件禁用与预设，并展示字段报错", { timeout: 10000 }, () => {
  const schema = makeTestSchema();
  let latest: Record<string, SetupFieldValue> = {};
  const view = render(
    <StatefulHarness
      schema={schema}
      fieldErrors={{ "demo.sectors": "至少选择一个板块" }}
      onSnapshot={(v) => {
        latest = v;
      }}
    />,
  );

  // 初始隐藏条件字段
  assert.equal(view.queryByRole("group", { name: "策略模式" }), null);
  assert.equal(view.queryByLabelText("自定义备注（填空）"), null);

  // 多选功能：勾选创业板，科创板禁用
  const chinext = view.getByLabelText("创业板") as HTMLInputElement;
  const star = view.getByLabelText(/科创板/) as HTMLInputElement;
  assert.equal(star.disabled, true);
  fireEvent.click(chinext);
  assert.deepEqual(latest["demo.sectors"], { type: "string_list", value: ["main", "chinext"] });

  // 字段级报错与只读提示、表格渲染
  assert.ok(view.getByText("至少选择一个板块"));
  assert.ok(view.getByText("这是一条后端下发的提示"));
  assert.ok(view.getByText("600101"));

  // 点击快捷预设：同时打开开关、切到自定义、填入备注，并触发条件锁定
  fireEvent.click(view.getByRole("button", { name: "快捷预设A" }));
  const noteInput = view.getByLabelText("自定义备注（填空）") as HTMLInputElement;
  assert.equal(noteInput.value, "预设填空值");
  const lockedInput = view.getByLabelText("条件锁定费率") as HTMLInputElement;
  assert.equal(lockedInput.disabled, true);
  assert.ok(view.getByText("开启扩展功能时该费率已锁定"));

  // 填空修改
  fireEvent.change(noteInput, { target: { value: "用户手填" } });
  assert.deepEqual(latest["demo.custom_note"], { type: "string", value: "用户手填" });
});
