// @vitest-environment jsdom
import { afterEach, describe, expect, test, vi } from "vitest";
import { cleanup, render, fireEvent } from "@testing-library/react";
import { WasmEngineStatusBar } from "./WasmEngineStatusBar.tsx";

afterEach(cleanup);

describe("WasmEngineStatusBar", () => {
  test("下载中展示流式字节进度、百分比与重试按钮", () => {
    const onRetry = vi.fn();
    const view = render(
      <WasmEngineStatusBar
        onRetry={onRetry}
        progressOverride={{
          phase: "downloading",
          receivedBytes: 5 * 1024 * 1024,
          totalBytes: 20 * 1024 * 1024,
          message: "downloading",
        }}
      />,
    );
    expect(view.getByText(/5\.0 MB \/ 20\.0 MB \(25%\)/)).toBeTruthy();
    fireEvent.click(view.getByRole("button", { name: "重试" }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  test("就绪后展示简洁状态且隐藏重试按钮；失败后展示重新下载按钮", () => {
    const onRetry = vi.fn();
    const readyView = render(
      <WasmEngineStatusBar
        onRetry={onRetry}
        progressOverride={{
          phase: "ready",
          receivedBytes: 10 * 1024 * 1024,
          totalBytes: 10 * 1024 * 1024,
          message: "ready",
        }}
      />,
    );
    expect(readyView.getByText("本地 WASM 行情引擎已就绪")).toBeTruthy();
    expect(readyView.queryByRole("button")).toBeNull();

    const errView = render(
      <WasmEngineStatusBar
        onRetry={onRetry}
        progressOverride={{
          phase: "error",
          receivedBytes: 0,
          totalBytes: null,
          message: "网络超时",
        }}
      />,
    );
    expect(errView.getByRole("alert").textContent).toContain("网络超时");
    fireEvent.click(errView.getByRole("button", { name: "重新下载" }));
    expect(onRetry).toHaveBeenCalledTimes(1);
    cleanup();

    const resumeErrView = render(
      <WasmEngineStatusBar
        onRetry={onRetry}
        progressOverride={{
          phase: "error",
          receivedBytes: 4 * 1024 * 1024,
          totalBytes: 16 * 1024 * 1024,
          message: "下载停滞",
        }}
      />,
    );
    expect(resumeErrView.getByRole("alert").textContent).toContain("已缓存 4.0 MB");
    fireEvent.click(resumeErrView.getByRole("button", { name: "断点续传" }));
    expect(onRetry).toHaveBeenCalledTimes(2);
  });
});
