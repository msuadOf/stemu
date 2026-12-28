import {
  parseIndicatorResults,
  type IndicatorInput,
  type IndicatorKdj,
  type IndicatorMacd,
  type IndicatorResults,
  type IndicatorResultState,
  type OhlcIndicatorInput,
} from "../market/indicator-results.ts";

/** 与 packages/engine/src/indicators.rs 的 EmaSmoother 完全一致：首值直接作为种子。 */
class EmaSmoother {
  private readonly alpha: number;
  private readonly oneMinusAlpha: number;
  private previous: number | null = null;

  constructor(alpha: number) {
    this.alpha = alpha;
    this.oneMinusAlpha = 1 - alpha;
  }

  advance(value: number): number {
    const current = this.previous === null
      ? value
      : this.previous * this.oneMinusAlpha + value * this.alpha;
    this.previous = current;
    return current;
  }
}

function validateInput(prices: readonly number[], candles: readonly OhlcIndicatorInput[]): void {
  for (let i = 0; i < prices.length; i += 1) {
    if (!Number.isFinite(prices[i])) {
      throw new RangeError(`价格序列第 ${i} 项必须为有限数值`);
    }
  }
  for (let i = 0; i < candles.length; i += 1) {
    const bar = candles[i];
    if (!Number.isFinite(bar.high) || !Number.isFinite(bar.low) || !Number.isFinite(bar.close)) {
      throw new RangeError(`OHLC 序列第 ${i} 项必须为有限数值`);
    }
    if (bar.high < bar.low) {
      throw new RangeError(`OHLC 序列第 ${i} 项最高价不能低于最低价`);
    }
    if (bar.close < bar.low || bar.close > bar.high) {
      throw new RangeError(`OHLC 序列第 ${i} 项收盘价必须落在最高价与最低价之间`);
    }
  }
}

function computeMacd(prices: readonly number[]): IndicatorMacd {
  const fastSmoother = new EmaSmoother(2 / 13);
  const slowSmoother = new EmaSmoother(2 / 27);
  const signalSmoother = new EmaSmoother(0.2);
  const dif: number[] = new Array(prices.length);
  const dea: number[] = new Array(prices.length);
  const histogram: number[] = new Array(prices.length);
  for (let i = 0; i < prices.length; i += 1) {
    const fast = fastSmoother.advance(prices[i]);
    const slow = slowSmoother.advance(prices[i]);
    const d = fast - slow;
    const s = signalSmoother.advance(d);
    dif[i] = d;
    dea[i] = s;
    histogram[i] = (d - s) * 2;
  }
  return { dif, dea, histogram };
}

function rsv(close: number, high: number, low: number): number {
  return high === low ? 50 : ((close - low) / (high - low)) * 100;
}

function computeKdjFromArrays(
  highs: readonly number[],
  lows: readonly number[],
  closes: readonly number[],
): IndicatorKdj {
  let prevK = 50;
  let prevD = 50;
  const k: number[] = new Array(closes.length);
  const d: number[] = new Array(closes.length);
  const j: number[] = new Array(closes.length);
  for (let i = 0; i < closes.length; i += 1) {
    const start = Math.max(0, i - 8);
    let high = Number.NEGATIVE_INFINITY;
    let low = Number.POSITIVE_INFINITY;
    for (let idx = start; idx <= i; idx += 1) {
      if (highs[idx] > high) high = highs[idx];
      if (lows[idx] < low) low = lows[idx];
    }
    const rawRsv = rsv(closes[i], high, low);
    prevK = (prevK * 2) / 3 + rawRsv / 3;
    prevD = (prevD * 2) / 3 + prevK / 3;
    k[i] = prevK;
    d[i] = prevD;
    j[i] = 3 * prevK - 2 * prevD;
  }
  return { k, d, j };
}

/**
 * 纯前端 MACD(12,26,9) 与 KDJ(9,3,3) 计算，与 Rust 引擎 `packages/engine/src/indicators.rs`
 * 保持逐公式等价，不静默产出 NaN/Infinity。
 */
export function calculateFrontendIndicators(input: IndicatorInput): IndicatorResults {
  const prices = input.prices;
  const candles = input.candles ?? [];
  validateInput(prices, candles);
  const macd = computeMacd(prices);
  const priceKdj = computeKdjFromArrays(prices, prices, prices);
  const candleKdj = computeKdjFromArrays(
    candles.map((bar) => bar.high),
    candles.map((bar) => bar.low),
    candles.map((bar) => bar.close),
  );
  return parseIndicatorResults({ macd, priceKdj, candleKdj }, prices.length, candles.length);
}

export function computeFrontendIndicatorState(
  input: IndicatorInput,
  enabled: boolean,
): IndicatorResultState {
  if (!enabled) return { kind: "idle" };
  try {
    return { kind: "ready", value: calculateFrontendIndicators(input) };
  } catch (error) {
    return {
      kind: "error",
      message: error instanceof Error ? `${error.name}: ${error.message}` : String(error),
    };
  }
}
