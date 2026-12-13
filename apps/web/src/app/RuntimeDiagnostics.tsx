import { useEffect, useState } from "react";
import { runtimeLog } from "./runtime-log.ts";

function LogText({ text }: { text: string }) {
  const [status, setStatus] = useState("");
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setStatus("日志已复制");
    } catch (error) { setStatus(`复制失败，请手动选择日志。\n${String(error)}`); }
  }
  return <>
    <button type="button" onClick={() => void copy()}>复制运行日志</button>
    {status && <span role="status">{status}</span>}
    <pre tabIndex={0}>{text}</pre>
  </>;
}

export function RuntimeDiagnostics() {
  const log = runtimeLog;
  const [verbose, setVerbose] = useState(log?.verbose);
  const [current, setCurrent] = useState("");
  if (!log) return null;
  return <details className="runtime-diagnostics" onToggle={event => {
    if (event.currentTarget.open) setCurrent(log.text());
  }}>
    <summary>运行日志与调试</summary>
    <label><input type="checkbox" checked={verbose} onChange={event => {
      log.setVerbose(event.target.checked);
      setVerbose(log.verbose);
    }} />在 Console 逐批打印行情和运行事件</label>
    <p>按 F12 打开 Console，搜索 [游戏运行]。详细日志会影响性能。默认每 5 秒采样，日切和错误立即记录。</p>
    {log.storageError && <p role="alert">{log.storageError}</p>}
    <button type="button" onClick={() => setCurrent(log.text())}>更新显示</button>
    {current && <><h4>本页运行记录</h4><LogText text={current} /></>}
    {log.previous && <><h4>上次保存的运行记录</h4><LogText text={log.previous} /></>}
    {!current && !log.previous && <p>暂无运行记录</p>}
  </details>;
}

export function RuntimeAlerts() {
  const [report, setReport] = useState("");
  useEffect(() => runtimeLog?.listen(setReport), []);
  if (!report) return null;
  return <aside className="runtime-diagnostics runtime-alert" role="alert">
    <h3>游戏运行异常</h3>
    <button type="button" onClick={() => setReport("")}>关闭提示</button>
    <LogText text={report} />
  </aside>;
}
