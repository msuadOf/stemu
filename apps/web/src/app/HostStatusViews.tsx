import type { StartupTarget } from "../host/startup-policy.ts";
import { runtimeLog } from "./runtime-log.ts";
import { RuntimeDiagnostics } from "./RuntimeDiagnostics.tsx";
import { Button, HTMLSelect } from "@blueprintjs/core";
import { useEffect, useState, type ReactNode } from "react";
import type { DeliveryMode } from "../host/engine-host.ts";
import type { HostFailure } from "../host/host-update.ts";
import { buildErrorFeedback, copyErrorFeedback, type FeedbackClipboard, type FeedbackCopyStatus } from "./error-details.ts";

export interface FatalHostErrorProps {
  readonly error: string | HostFailure;
  readonly onRetry: () => void;
  readonly clipboard?: FeedbackClipboard | null;
  readonly startupLog?: readonly string[];
  readonly title?: string;
  readonly description?: string;
  readonly mode?: StartupTarget["kind"];
  readonly gameTick?: number;
  readonly gameGeneration?: string;
}

export function FeedbackCopyButton({ onCopy }: { onCopy: (report: (status: FeedbackCopyStatus) => void) => Promise<void> }) {
  const [status, setStatus] = useState<FeedbackCopyStatus | null>(null);
  return <div>
    <Button onClick={() => void onCopy(setStatus)} disabled={status?.kind === "copying"}>复制错误反馈</Button>
    {status !== null && <p role={status.kind === "failed" ? "alert" : "status"} aria-live="polite">{status.message}</p>}
  </div>;
}

export function FatalHostError({ error, onRetry, clipboard, startupLog, title = "游戏已崩溃", description = "行情引擎或协议无法继续。请查看真实错误详情并反馈；刷新重试不保证解决原因，且会丢失未保存的日内进度。", gameTick, gameGeneration, mode }: FatalHostErrorProps) {
  const progress = gameTick === undefined ? undefined : runtimeLog?.progress;
  const report = buildErrorFeedback(error, startupLog, progress, mode);
  useEffect(() => { runtimeLog?.failure(report); }, [report]);
  return <div className="app-error" role="alert" aria-live="assertive" data-game-tick={gameTick} data-game-generation={gameGeneration}>
    <h2>{title}</h2>
    <p>{description}</p>
    <Button intent="primary" onClick={onRetry}>刷新页面重试</Button>
    <FeedbackCopyButton onCopy={(report) => copyErrorFeedback(error, report, clipboard, startupLog, progress, mode)} />
    {typeof error === "string" && <pre>{error}</pre>}
    <RuntimeDiagnostics />
    <pre aria-label="错误反馈详情">{report}</pre>
  </div>;
}

export function SpeedMetricsAlert({ error }: { error: string | null }) {
  return error === null ? null : <div className="speed-metrics-error" role="alert">{error}</div>;
}

interface DeliveryModeControlProps {
  mode: DeliveryMode | null;
  modes: readonly DeliveryMode[];
  labels: Record<DeliveryMode, string>;
  onChange: (mode: DeliveryMode) => void;
}

export function DeliveryModeControl({ mode, modes, labels, onChange }: DeliveryModeControlProps) {
  if (mode === null || modes.length === 0) return null;
  return <label className="delivery-mode-control">
    <span>刷新</span>
    <HTMLSelect
      className="delivery-select"
      aria-label="客户端 Publisher 刷新模式"
      value={mode}
      onChange={(event) => onChange(event.target.value as DeliveryMode)}
      options={modes.map((supportedMode) => ({ label: labels[supportedMode], value: supportedMode }))}
    />
  </label>;
}

/** 未确认的 spawn failure 与当前页面并列，避免 fatal 或宿主重选吞掉报告。 */
export function HostSpawnFailureReport({ failures, onDismiss, children }: {
  readonly failures: readonly HostFailure[];
  readonly onDismiss: () => void;
  readonly children: ReactNode;
}) {
  return <>
    {failures.length > 0 && <section className="app-error" role="alert" aria-live="assertive" aria-label="Worker 创建失败报告">
      <h2>Worker 创建失败：{failures.length} 条</h2>
      <p>子 Worker 创建未成功；请查看详情并反馈。报告会保留到你关闭，当前引擎是否可继续由其实际状态决定。</p>
      <Button onClick={onDismiss}>关闭报告</Button>
      {failures.map((failure, index) => <div key={index}>
        <h3>第 {index + 1} 条</h3>
        <FeedbackCopyButton onCopy={(report) => copyErrorFeedback(failure, report)} />
        <pre aria-label={`Worker 创建失败详情 ${index + 1}`}>{buildErrorFeedback(failure)}</pre>
      </div>)}
    </section>}
    {children}
  </>;
}

export function StartupStatus({ startedAt, log, canReload = true }: { canReload?: boolean; startedAt: number; log: readonly { message: string; line: string }[] }) {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const timer = window.setInterval(() => setSeconds(Math.floor((performance.now() - startedAt) / 1000)), 1000);
    return () => window.clearInterval(timer);
  }, [startedAt]);
  const latest = log.at(-1);
  return <>
    <p role="status" aria-live="polite">{latest?.message ?? "正在加载行情引擎"}…</p>
    <span>已用 {seconds} 秒</span>
    {log.length > 1 && <div role="log" aria-label="启动记录" className="startup-log">
      {log.slice(0, -1).map(({ line }, index) => <div key={index}>{line}</div>)}
    </div>}
    {canReload && seconds >= 5 && <Button onClick={() => window.location.reload()}>刷新页面重试</Button>}
  </>;
}
