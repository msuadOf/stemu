// @vitest-environment jsdom
import { afterEach, expect, test } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { useMobileUiController } from "./useMobileUiController.ts";
import index from "../../index.html?raw";

afterEach(cleanup);

test("进入详情、切换股票、旋转及返回时更新标题并恢复焦点", () => {
  expect(new DOMParser().parseFromString(index, "text/html").title).toBe("股票模拟游戏");
  const trigger = document.createElement("button");
  const back = document.createElement("button");
  back.className = "msd-back";
  document.body.append(trigger, back);
  try {
    const { result, rerender } = renderHook(
      ({ code, orientation }: { code: string; orientation: "portrait" | "landscape" }) =>
        useMobileUiController(orientation, code),
      { initialProps: { code: "600101", orientation: "portrait" as "portrait" | "landscape" } },
    );
    expect(document.title).toBe("股票模拟游戏");
    trigger.focus();
    act(() => result.current.openDetail("600101"));
    expect(document.activeElement).toBe(back);
    expect(document.title).toBe("稳健实业 — 股票模拟游戏");
    rerender({ code: "002156", orientation: "portrait" });
    expect(document.title).toBe("芯片科技 — 股票模拟游戏");
    rerender({ code: "002156", orientation: "landscape" });
    expect(document.title).toBe("股票模拟游戏");
    rerender({ code: "002156", orientation: "portrait" });
    expect(document.title).toBe("芯片科技 — 股票模拟游戏");
    act(() => result.current.openDetail("002156"));
    expect(document.title).toBe("芯片科技 — 股票模拟游戏");
    act(() => result.current.dispatchMobileUi({ type: "back" }));
    expect(document.title).toBe("股票模拟游戏");
    expect(document.activeElement).toBe(trigger);
  } finally { trigger.remove(); back.remove(); }
});
