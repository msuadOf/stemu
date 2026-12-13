// @vitest-environment jsdom
import assert from "node:assert/strict";
import { act } from "@testing-library/react";
import { test, vi } from "vitest";
import { createRoot } from "react-dom/client";
import { renderApp } from "../render-app.tsx";

vi.mock("react-dom/client", async original => {
  const client = await original<typeof import("react-dom/client")>();
  return { ...client, createRoot: vi.fn(client.createRoot) };
});
vi.mock("react-redux", async original => ({
  ...await original<typeof import("react-redux")>(),
  Provider() { throw new Error("状态容器初始化失败"); },
}));

test("真实入口在 Provider 初始化失败时仍可展示错误反馈", () => {
  const container = document.createElement("div");
  function expectedError(event: ErrorEvent) {
    if (event.error?.message === "状态容器初始化失败") event.preventDefault();
  }
  window.addEventListener("error", expectedError);
  const originalError = console.error;
  const report = vi.spyOn(console, "error").mockImplementation((message, ...details) => {
    if (!String(message).includes("The above error occurred in the <Provider> component")) originalError(message, ...details);
  });
  try {
    act(() => renderApp(container));
    const alert = container.querySelector('[role="alert"]');
    assert.ok(alert);
    assert.match(alert.textContent, /状态容器初始化失败/);
    assert.match(alert.textContent, /复制错误反馈/);
  } finally {
    window.removeEventListener("error", expectedError);
    report.mockRestore();
    act(() => vi.mocked(createRoot).mock.results[0]?.value.unmount());
  }
});
