import { useId, useState } from "react";
import { STOCK_NAMES } from "../config/defaults.ts";
import type { QuickTrading, TradeSide } from "./quick-trading.ts";
import { checkSplitPlan, pricingText, remainingLots, SPLIT_INTERVAL_OPTIONS, SPLIT_STATUS_LABELS, type SplitJob } from "./split-order.ts";
import { useTradeRevision } from "./QuickTradingContext.ts";
import "./split-order.css";

const SIDE_LABELS: Record<TradeSide, string> = { Buy: "买入", Sell: "卖出" };
function SplitJobRow({ trading, job, notice }: { trading: QuickTrading; job: SplitJob; notice(message: string): void }) {
  const percent = Math.round(job.submittedLots / job.plan.totalLots * 100);
  const act = (action: () => void) => { try { action(); } catch (failure) { notice(failure instanceof Error ? failure.message : String(failure)); } };
  const active = job.status === "running" || job.status === "paused";
  return <li className="split-job" data-status={job.status} data-side={job.plan.side}>
    <div className="split-job-head">
      <strong className={job.plan.side === "Buy" ? "up" : "down"}>{SIDE_LABELS[job.plan.side]}</strong>
      <span>{STOCK_NAMES[job.plan.code] ?? job.plan.code} <span className="mono">{job.plan.code}</span></span>
      <span className="split-job-status">{SPLIT_STATUS_LABELS[job.status]}</span>
    </div>
    <div className="split-job-progress" role="progressbar" aria-label={`拆单 #${job.id} 已提交进度`} aria-valuemin={0} aria-valuemax={job.plan.totalLots} aria-valuenow={job.submittedLots} aria-valuetext={`已提交 ${job.submittedLots} / ${job.plan.totalLots} 手`}>
      <span style={{ width: `${percent}%` }} />
    </div>
    <div className="split-job-facts">
      <span>已提交 {job.submittedLots} / {job.plan.totalLots} 手 · {job.submissions} 笔</span>
      <span>每笔 {job.plan.sliceLots} 手 · 间隔 {job.plan.intervalSeconds} 游戏秒 · {pricingText(job.plan.pricing)}{job.plan.waitForWorking ? " · 等待挂单完结" : ""}</span>
    </div>
    <div className="split-job-message" role="status">{job.message}</div>
    <div className="split-job-actions">
      {job.status === "running" && <button type="button" onClick={() => act(() => trading.pauseSplit(job.id))}>暂停</button>}
      {job.status === "paused" && <button type="button" onClick={() => act(() => trading.resumeSplit(job.id))}>恢复</button>}
      {active && <button type="button" onClick={() => act(() => trading.stopSplit(job.id))}>停止（剩余 {remainingLots(job)} 手不再提交）</button>}
      {!active && <button type="button" onClick={() => act(() => trading.removeSplit(job.id))}>移除记录</button>}
    </div>
  </li>;
}

/**
 * 拆单任务面板：总量按游戏时间间隔逐笔提交。进度为“已提交”，不是成交。
 * 价格方式取自同方向委托票面并在创建时冻结。
 */
export function SplitOrderPanel({ trading, code, notice }: { trading: QuickTrading; code: string; notice(message: string): void }) {
  useTradeRevision(trading);
  const id = useId();
  const [side, setSide] = useState<TradeSide>("Buy");
  const [totalText, setTotalText] = useState("10");
  const [sliceText, setSliceText] = useState("1");
  const [intervalSeconds, setIntervalSeconds] = useState<number>(5);
  const [waitForWorking, setWaitForWorking] = useState(true);
  const [touched, setTouched] = useState(false);
  const check = checkSplitPlan({ totalText, sliceText, intervalSeconds });
  const pricing = trading.draft(code, side);
  const jobs = trading.splitJobs();
  const fieldError = (field: "total" | "slice" | "interval") => touched && !check.ok && check.field === field ? check.message : null;
  const start = () => {
    setTouched(true);
    if (!check.ok) return;
    try {
      const job = trading.startSplit({ code, side, totalText, sliceText, intervalSeconds, waitForWorking });
      notice(`已创建拆单任务 #${job.id}：${SIDE_LABELS[side]} ${code} 共 ${job.plan.totalLots} 手，每笔 ${job.plan.sliceLots} 手；进度为已提交数量，成交以引擎回报为准`);
    } catch (failure) { notice(`拆单任务创建失败：${failure instanceof Error ? failure.message : String(failure)}`); }
  };
  return <section className="split-order" aria-labelledby={`${id}-title`}>
    <h4 id={`${id}-title`} className="split-order-title">拆单任务 <small>持续分笔买卖</small></h4>
    <div className="split-order-form">
      <div className="split-order-side" role="group" aria-label="拆单方向">{(["Buy", "Sell"] as const).map(value => <button key={value} type="button" aria-label={`拆单方向${SIDE_LABELS[value]}`} aria-pressed={side === value} className={value === "Buy" ? "up" : "down"} onClick={() => setSide(value)}>{SIDE_LABELS[value]}</button>)}</div>
      <label>总量（手）<input inputMode="numeric" value={totalText} aria-invalid={fieldError("total") !== null} aria-describedby={fieldError("total") ? `${id}-error` : undefined} onChange={event => setTotalText(event.target.value)} /></label>
      <label>每笔（手）<input inputMode="numeric" value={sliceText} aria-invalid={fieldError("slice") !== null} aria-describedby={fieldError("slice") ? `${id}-error` : undefined} onChange={event => setSliceText(event.target.value)} /></label>
      <label>间隔<select aria-label="拆单间隔（游戏秒）" value={intervalSeconds} onChange={event => setIntervalSeconds(Number(event.target.value))}>{SPLIT_INTERVAL_OPTIONS.map(value => <option key={value} value={value}>{value} 秒</option>)}</select></label>
      <label className="split-order-wait"><input type="checkbox" checked={waitForWorking} onChange={event => setWaitForWorking(event.target.checked)} />上一笔有挂单或未回执时暂缓</label>
      <button type="button" className={`split-order-start ${side === "Buy" ? "up" : "down"}`} onClick={start}>开始拆单{SIDE_LABELS[side]}</button>
    </div>
    <p className="split-order-note">价格方式：{pricingText(pricing)}（取自{SIDE_LABELS[side]}委托票面，创建时冻结）。{check.ok ? `预计 ${Math.ceil(check.totalLots / check.sliceLots)} 笔。` : ""}每笔仍按整手、可卖、T+1 与资金预检，最终以引擎受理为准；暂停行情不下单，读档或重新同步会停止任务。</p>
    {touched && !check.ok && <p id={`${id}-error`} className="field-error" role="alert">{check.message}</p>}
    {jobs.length > 0 && <ul className="split-job-list" aria-label="拆单任务列表">{jobs.map(job => <SplitJobRow key={job.id} trading={trading} job={job} notice={notice} />)}</ul>}
  </section>;
}
