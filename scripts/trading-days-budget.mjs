import { cpus } from "node:os";
import { setTimeout as wait } from "node:timers/promises";

function sample() {
  let total = 0;
  let idle = 0;
  for (const { times } of cpus()) {
    idle += times.idle;
    total += times.user + times.nice + times.sys + times.idle + times.irq;
  }
  return { idle, total };
}

export function tradingDaysBudget(start, end) {
  const elapsed = end.total - start.total;
  const idle = end.idle - start.idle;
  if (elapsed <= 0 || idle < 0 || idle > elapsed) throw new Error("无法计算双日冒烟的 CPU 采样差值");
  return idle * 5 <= elapsed
    ? { testMs: 720000, batchMs: 780000 }
    : { testMs: 240000, batchMs: 300000 };
}

export async function measureTradingDaysBudget() {
  const start = sample();
  await wait(500);
  const end = sample();
  const budget = tradingDaysBudget(start, end);
  const busy = 1 - (end.idle - start.idle) / (end.total - start.total);
  console.log(`双日冒烟 CPU 占用 ${(busy * 100).toFixed(1)}%，单项 ${budget.testMs / 1000} 秒，整批 ${budget.batchMs / 1000} 秒`);
  return budget;
}
