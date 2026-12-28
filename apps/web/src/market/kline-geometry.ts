import type { KlinePoint } from "../components/PriceChart.tsx";

export const MOBILE_KLINE_DEFAULT_CAPACITY = 72;
export const MOBILE_KLINE_ZOOM_LEVELS = [120, 96, 72, 48, 30] as const;

export interface KlineViewport {
  capacity: number;
  offsetFromEnd: number;
}

export interface KlineWindow extends KlineViewport {
  start: number;
  end: number;
  maxOffset: number;
}

export type KlineViewportAction = "zoom-in" | "zoom-out" | "pan-left" | "pan-right" | "earliest" | "reset";

export interface CandleBodyPrices {
  top: number;
  bottom: number;
}

export interface CandleWickPrices {
  upper: { start: number; end: number };
  lower: { start: number; end: number };
}

/**
 * 蜡烛实体只连接当日开盘价和收盘价。昨收不参与实体边界，因而高开或低开时会保留跳空。
 */
export function candleBodyPrices(candle: Pick<KlinePoint, "open" | "close">): CandleBodyPrices {
  if (!Number.isFinite(candle.open) || candle.open < 0 || !Number.isFinite(candle.close) || candle.close < 0) {
    throw new RangeError(`invalid candle body: open=${candle.open}, close=${candle.close}`);
  }
  return {
    top: Math.max(candle.open, candle.close),
    bottom: Math.min(candle.open, candle.close),
  };
}

/**
 * 影线只连接最高/最低价与实体边界，不能贯穿空心上涨实体。
 */
export function candleWickPrices(candle: Pick<KlinePoint, "open" | "close" | "high" | "low">): CandleWickPrices {
  if (!Number.isFinite(candle.high) || candle.high < 0 || !Number.isFinite(candle.low) || candle.low < 0) {
    throw new RangeError(`invalid candle wick: high=${candle.high}, low=${candle.low}`);
  }
  const body = candleBodyPrices(candle);
  if (candle.high < body.top || candle.low > body.bottom) {
    throw new RangeError(`invalid candle range: high=${candle.high}, bodyTop=${body.top}, bodyBottom=${body.bottom}, low=${candle.low}`);
  }
  return {
    upper: { start: candle.high, end: body.top },
    lower: { start: body.bottom, end: candle.low },
  };
}

/** 用每个真实成交/价格点更新当日 OHLC，避免 tick 末价吞掉盘中极值和影线。 */
export function updateDailyCandle(existing: KlinePoint | undefined, time: KlinePoint["time"], price: number, volume: number): KlinePoint {
  if (!Number.isFinite(price) || price < 0 || !Number.isSafeInteger(volume) || volume < 0) {
    throw new RangeError(`invalid daily candle point: price=${price}, volume=${volume}`);
  }
  if (!existing) return { time, open: price, high: price, low: price, close: price, volume };
  return {
    ...existing,
    high: Math.max(existing.high, price),
    low: Math.min(existing.low, price),
    close: price,
    volume,
  };
}

export function klineWindow(total: number, capacity: number, offsetFromEnd: number): KlineWindow {
  if (!Number.isInteger(total) || total < 0 || !Number.isInteger(capacity) || capacity <= 0 || !Number.isInteger(offsetFromEnd) || offsetFromEnd < 0) {
    throw new RangeError(`invalid K-line window: total=${total}, capacity=${capacity}, offset=${offsetFromEnd}`);
  }
  const maxOffset = Math.max(0, total - capacity);
  const normalizedOffset = Math.min(offsetFromEnd, maxOffset);
  const end = total - normalizedOffset;
  return {
    start: Math.max(0, end - capacity),
    end,
    capacity,
    offsetFromEnd: normalizedOffset,
    maxOffset,
  };
}

export function reduceKlineViewport(viewport: KlineViewport, total: number, action: KlineViewportAction): KlineViewport {
  const zoomIndex = MOBILE_KLINE_ZOOM_LEVELS.indexOf(viewport.capacity as (typeof MOBILE_KLINE_ZOOM_LEVELS)[number]);
  if (zoomIndex < 0) throw new RangeError(`unsupported K-line zoom capacity: ${viewport.capacity}`);
  let capacity = viewport.capacity;
  let offsetFromEnd = viewport.offsetFromEnd;
  if (action === "zoom-in") capacity = MOBILE_KLINE_ZOOM_LEVELS[Math.min(zoomIndex + 1, MOBILE_KLINE_ZOOM_LEVELS.length - 1)];
  else if (action === "zoom-out") capacity = MOBILE_KLINE_ZOOM_LEVELS[Math.max(zoomIndex - 1, 0)];
  else if (action === "pan-left") offsetFromEnd += Math.max(1, Math.floor(capacity / 4));
  else if (action === "pan-right") offsetFromEnd = Math.max(0, offsetFromEnd - Math.max(1, Math.floor(capacity / 4)));
  else if (action === "earliest") offsetFromEnd = Math.max(0, total - capacity);
  else if (action === "reset") return { capacity: MOBILE_KLINE_DEFAULT_CAPACITY, offsetFromEnd: 0 };
  else action satisfies never;
  const normalized = klineWindow(total, capacity, offsetFromEnd);
  return { capacity: normalized.capacity, offsetFromEnd: normalized.offsetFromEnd };
}

export interface ChartSlotGeometry {
  center: number;
  markWidth: number;
}

/** 将每个交易日映射到共享横轴槽位，供 K 线、成交量与指标复用。 */
export function chartSlotGeometry(index: number, count: number, width = 390, capacity = count): ChartSlotGeometry {
  if (!Number.isInteger(index) || index < 0 || index >= count) {
    throw new RangeError(`chart slot index ${index} is outside 0..${count - 1}`);
  }
  if (!Number.isInteger(count) || count <= 0 || !Number.isFinite(width) || width <= 0) {
    throw new RangeError(`invalid chart slot geometry: count=${count}, width=${width}`);
  }
  if (!Number.isInteger(capacity) || capacity < count) {
    throw new RangeError(`chart slot capacity ${capacity} must cover ${count} points`);
  }
  const slotWidth = width / capacity;
  const defaultGap = width / MOBILE_KLINE_DEFAULT_CAPACITY * 0.3;
  const slotGap = Math.min(slotWidth * 0.3, defaultGap);
  return {
    center: (index + 0.5) * slotWidth,
    markWidth: capacity >= MOBILE_KLINE_DEFAULT_CAPACITY ? slotWidth * 0.7 : Math.min(slotWidth - slotGap, 10),
  };
}
