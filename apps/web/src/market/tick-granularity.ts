/** 仿真时间步长预设：每 tick 对应的交易时间粒度。 */
export type SimulationTickGranularity = "1s" | "10s" | "1m";

export const TICK_LABELS = { "1s": "1秒/t", "10s": "10秒/t", "1m": "1分/t" };
export const TICK_DESCRIPTIONS = { "1s": "1秒/tick", "10s": "10秒/tick", "1m": "1分钟/tick" };

/** 自定义交易日沿用原界面的近似分类，不参与引擎时钟计算。 */
export function tickGranularityOf(ticks: number): SimulationTickGranularity {
  return ticks <= 300 ? "1m" : ticks <= 2000 ? "10s" : "1s";
}
