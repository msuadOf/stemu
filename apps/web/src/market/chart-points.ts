import type { UTCTimestamp } from "lightweight-charts";
import type { Cents } from "../types/engine.ts";

export interface PricePoint {
  time: number;
  value: number; // 元（yuan）
  /** 宽基 ETF 实时参考净值（IOPV，元），由后端逐 tick 计算下发；非 ETF 为 undefined。 */
  iopv?: number;
  volume?: number;
  buy?: boolean;
  cumulativeTurnoverCents?: string;
  cumulativeVolumeShares?: number;
  cumulativeTradeCount?: number;
}

export interface KlinePoint {
  time: UTCTimestamp;
  open: number;
  high: number;
  low: number;
  close: number;
  rawPrices?: Readonly<{ open: Cents; high: Cents; low: Cents; close: Cents }>;
  /** 当日真实成交股数；手工构造的展示数据可省略。 */
  volume?: number;
  /** 仅真实逐笔可对账的交易日存在；预置合成历史不伪造该统计。 */
  tradeStats?: { turnoverCents: string; tradeCount: number };
}
