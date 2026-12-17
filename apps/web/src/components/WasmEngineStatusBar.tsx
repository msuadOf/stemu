import { useEffect, useState } from "react";
import {
  getPagesEngineProgress,
  subscribePagesEngineProgress,
  type PagesEngineProgress,
} from "../host/pages-engine.ts";
import "./wasm-engine-status.css";

interface Props {
  readonly onRetry: () => void;
  /** 可选外部进度注入（用于测试或特殊宿主覆盖）。 */
  readonly progressOverride?: PagesEngineProgress;
}

function formatMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function WasmEngineStatusBar({ onRetry, progressOverride }: Props) {
  const [liveProgress, setLiveProgress] = useState<PagesEngineProgress>(() =>
    getPagesEngineProgress(),
  );
  useEffect(() => {
    if (progressOverride !== undefined) return;
    return subscribePagesEngineProgress(setLiveProgress);
  }, [progressOverride]);

  const progress = progressOverride ?? liveProgress;
  const pct =
    progress.phase === "ready"
      ? 100
      : progress.phase === "downloading" &&
          progress.totalBytes !== null &&
          progress.totalBytes > 0
        ? Math.min(99, Math.round((progress.receivedBytes / progress.totalBytes) * 100))
        : null;

  const detail = (() => {
    switch (progress.phase) {
      case "ready":
        return "本地 WASM 行情引擎已就绪";
      case "compiling":
        return progress.receivedBytes > 0
          ? `正在编译本地引擎（已下载 ${formatMb(progress.receivedBytes)}）…`
          : "正在编译本地引擎…";
      case "downloading":
        if (progress.totalBytes !== null && progress.totalBytes > 0) {
          return `流式下载本地引擎 · ${formatMb(progress.receivedBytes)} / ${formatMb(progress.totalBytes)} (${pct}%)`;
        }
        return progress.receivedBytes > 0
          ? `流式下载本地引擎 · 已接收 ${formatMb(progress.receivedBytes)}`
          : "正在连接本地引擎…";
      case "error":
        return progress.receivedBytes > 0
          ? `下载中断（已缓存 ${formatMb(progress.receivedBytes)}，支持断点续传）：${progress.message}`
          : `引擎加载失败：${progress.message}`;
      case "idle":
        return "正在准备本地行情引擎…";
    }
  })();

  const indeterminate =
    progress.phase === "compiling" ||
    progress.phase === "idle" ||
    (progress.phase === "downloading" && pct === null);

  return (
    <div
      className="wasm-engine-bar"
      data-phase={progress.phase}
      role={progress.phase === "error" ? "alert" : "status"}
      aria-live="polite"
    >
      <div className="wasm-engine-bar-row">
        <span className="wasm-engine-dot" aria-hidden="true" />
        <span className="wasm-engine-text">{detail}</span>
        {progress.phase !== "ready" && (
          <button
            type="button"
            className="wasm-engine-retry"
            onClick={onRetry}
          >
            {progress.phase === "error"
              ? progress.receivedBytes > 0
                ? "断点续传"
                : "重新下载"
              : "重试"}
          </button>
        )}
      </div>
      {progress.phase !== "ready" && progress.phase !== "error" && (
        <div className="wasm-engine-track" aria-hidden="true">
          <div
            className={`wasm-engine-fill${indeterminate ? " is-indeterminate" : ""}`}
            style={pct !== null ? { width: `${pct}%` } : undefined}
          />
        </div>
      )}
    </div>
  );
}
