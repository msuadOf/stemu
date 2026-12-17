// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, describe, it } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { EtfStabilizationSetup } from "./EtfStabilizationSetup.tsx";
import {
  DEFAULT_ETF_STABILIZATION_DRAFT,
  type EtfStabilizationDraft,
} from "./etf-stabilization-draft.ts";

afterEach(cleanup);

describe("EtfStabilizationSetup", () => {
  it("使用统一 ToggleSwitch 与 Segmented 原语，开启平准基金自动联动开启宽基 ETF 并可切换策略与步长", () => {
    let draft: EtfStabilizationDraft = { ...DEFAULT_ETF_STABILIZATION_DRAFT };
    const { getByRole, rerender } = render(
      <EtfStabilizationSetup
        value={draft}
        onChange={(next) => {
          draft = next;
          rerender(<EtfStabilizationSetup value={draft} onChange={() => {}} />);
        }}
      />,
    );

    // 默认均为关闭，平准基金子选项未展开
    const stabSwitch = getByRole("switch", { name: /启用平准基金/ });
    assert.equal(stabSwitch.getAttribute("aria-checked"), null);
    assert.equal((stabSwitch as HTMLInputElement).checked, false);

    // 开启平准基金自动勾选宽基 ETF
    fireEvent.click(stabSwitch);
    assert.equal(draft.etfEnabled, true);
    assert.equal(draft.stabilizationEnabled, true);

    // 重新渲染后可切换干预强度、高位仓位策略与仿真时间步长
    rerender(
      <EtfStabilizationSetup
        value={draft}
        onChange={(next) => {
          draft = next;
        }}
      />,
    );

    fireEvent.click(getByRole("button", { name: "强力" }));
    assert.equal(draft.stabilizationPreset, "Strong");

    fireEvent.click(getByRole("button", { name: "高位企稳回补底仓" }));
    assert.equal(draft.stabilizationInventoryPolicy, "RebalanceToTarget");

    fireEvent.click(getByRole("button", { name: "快节奏 1分钟" }));
    assert.equal(draft.tickGranularity, "1m");
  });
});
