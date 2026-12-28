import type { PriceLevel } from "../types/engine.ts";

/** 同一买卖方向内按最大挂单量归一；极小非零挂单保留 2% 可见色块。 */
export function orderBookDepthPercent(quantity: number, sideMaximum: number): number {
  if (!Number.isFinite(quantity) || quantity < 0) {
    throw new RangeError(`盘口挂单量必须是非负有限数，收到 ${String(quantity)}`);
  }
  if (!Number.isFinite(sideMaximum) || sideMaximum <= 0) {
    throw new RangeError(`盘口最大挂单量必须是正有限数，收到 ${String(sideMaximum)}`);
  }
  if (quantity === 0) return 0;
  return Math.min(100, Math.max(2, (quantity / sideMaximum) * 100));
}

export interface BookSlot {
  tradeSide: "Buy" | "Sell";
  levelIndex: number;
  label: string;
  level: PriceLevel | null;
}

/**
 * 把引擎按最优价优先提供的盘口深度映射成固定五档视图。
 * 空档只保留占位，不推算或伪造成交价格。
 */
export function buildFiveLevelBook(
  bids: PriceLevel[],
  asks: PriceLevel[],
  depth = 5,
): { sells: BookSlot[]; buys: BookSlot[] } {
  if (!Number.isSafeInteger(depth) || depth <= 0) throw new RangeError("盘口档位数必须是正整数");
  return {
    sells: Array.from({ length: depth }, (_, index) => {
      const rank = depth - index;
      return { tradeSide: "Buy", levelIndex: rank - 1, label: `卖${rank}`, level: asks[rank - 1] ?? null };
    }),
    buys: Array.from({ length: depth }, (_, index) => ({
      tradeSide: "Sell",
      levelIndex: index,
      label: `买${index + 1}`,
      level: bids[index] ?? null,
    })),
  };
}
