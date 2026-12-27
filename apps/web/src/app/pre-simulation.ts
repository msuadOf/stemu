import type { EngineHost } from "../host/engine-host.ts";
import type { HostFailure, HostUpdate } from "../host/host-update.ts";
import type { PausePreferences } from "../types/generated/PausePreferences.ts";

export const PRE_SIMULATION_DAYS = [1, 5, 20, 360] as const;

interface Options {
  days: number;
  speed: number;
  preferences: PausePreferences;
  onUpdate: Parameters<EngineHost["start"]>[0];
  onFatal: (failure: HostFailure) => void;
  cancelled(): boolean;
  hidden(): boolean;
  progress(message: string): void;
  committing(value: boolean): void;
}

const poll = () => new Promise<void>(resolve => setTimeout(resolve, 250));

/** 使用同一权威会话逐日运行。按交易日计数，休市日交由引擎日历推进。 */
export async function preSimulate(host: EngineHost, options: Options): Promise<string | null> {
  const { days, cancelled, progress } = options;
  if (!Number.isSafeInteger(days) || days <= 0) throw new Error("预模拟交易日数需要为正整数");
  if (!host.beginInitialization || !host.commitInitialization || !host.waitCheckpointIdle || !host.civilDate) {
    throw new Error("当前宿主不支持全量初始化所需的独立存档和交易日确认");
  }
  let failure: Error | undefined;
  let delivered = false;
  let accepting = false;
  // 预模拟阶段只消费最新权威基线，不向玩家发布中间增量或执行条件单。
  const update = (value: HostUpdate) => {
    if (delivered) return options.onUpdate(value);
    if (accepting && value.type === "baseline" && value.snapshot.day === days) {
      if (options.onUpdate(value) === false) throw new Error("预模拟结束后行情基线未被接受");
      delivered = true;
    }
    return true;
  };
  const fatal = (cause: HostFailure) => {
    failure = new Error(`全量初始化失败（${cause.where}）：${cause.message}`, { cause });
    if (delivered) options.onFatal(cause);
  };
  const stopped = () => {
    if (cancelled()) return true;
    if (failure) throw failure;
    return false;
  };
  await host.beginInitialization();
  if (stopped()) return null;
  await host.setSpeed(Infinity);
  if (stopped()) return null;
  await host.setPausePreferences({ pause_after_close: false, pause_before_open: true });
  let completed = -1;
  while (!stopped()) {
    // 隐藏页只允许当前交易日走到权威暂停点。并发 stop/start 可能越过刚发生的盘前暂停。
    if (options.hidden()) progress("全量初始化已在后台暂停，返回页面后继续");
    while (options.hidden()) {
      if (stopped()) return null;
      await poll();
    }
    if (stopped()) return null;
    progress(`正在全量初始化，已完成 ${Math.max(0, completed)} / ${days} 个交易日`);
    await host.start(update, fatal);
    while (!stopped()) {
      const metrics = await host.readSpeedMetrics();
      if (stopped()) return null;
      if (!metrics.running) break;
      await poll();
    }
    if (stopped()) return null;
    // 盘前暂停可能来自休市日起步，首次到达 day 0 合法。只以刷新后的已完成日数为准。
    accepting = true;
    await host.refreshBaseline();
    accepting = false;
    if (stopped()) return null;
    const day = host.day();
    if (!Number.isSafeInteger(day) || day <= completed || day > days || day > Math.max(1, completed + 1)) {
      throw new Error(`预模拟交易日进度异常：上次 ${completed}，本次 ${day}，目标 ${days}`);
    }
    completed = day;
    if (day === days) break;
  }
  if (stopped()) return null;
  if (!delivered) throw new Error("预模拟未收到目标交易日的行情基线");
  await host.setSpeed(options.speed);
  if (stopped()) return null;
  await host.setPausePreferences(options.preferences);
  if (stopped()) return null;
  const date = await host.civilDate();
  if (stopped()) return null;
  progress(`已完成 ${days} / ${days} 个交易日，正在确认 ${date} 盘前存档`);
  await host.waitCheckpointIdle();
  if (stopped()) return null;
  progress("正在提交预模拟存档，提交期间无法取消");
  options.committing(true);
  try {
    await host.commitInitialization();
  } finally {
    options.committing(false);
  }
  return stopped() ? null : date;
}
