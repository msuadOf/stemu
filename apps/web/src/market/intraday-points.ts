import type { PricePoint } from "../components/PriceChart.tsx";
import type { EngineEvent } from "../types/engine.ts";
import { moneyToChartNumber } from "../utils/money.ts";
import { AUCTION_VOLUME_LINES_PER_MINUTE, CALL_AUCTION_TICKS, TOTAL_TICKS_PER_DAY } from "../config/defaults.ts";

/** 竞价时间槽始终存在；没有可成交指示价时仅 price 为空，真实累计量仍保留。 */
export interface AuctionPoint {
  time: number;
  value: number | null;
  volume: number;
  buy: boolean;
}

/** 一个游戏世界分钟包含的 tick 数：每 tick = 游戏世界 1 秒。 */
export const TICKS_PER_TRADING_MINUTE = 60;

/**
 * 将单只股票的逐秒事件累积成一分钟分时点。
 *
 * Worker 会分批推送事件，因此聚合状态必须跨批次保存；到第 60 个 PriceTick
 * 才生成一个价格点和对应的一分钟成交量柱。
 */
export class MinutePointCollector {
  private currentDay: number | null = null;
  private currentMinute: number | null = null;
  private minuteOpeningVolume = 0;
  private lastDailyVolume = 0;
  private lastTradePrice: number | null = null;
  private previousMinutePrice: number | null = null;
  private currentMinutePrice: number | null = null;
  private readonly code: string;
  private readonly ticksPerMinute: number;
  private readonly ticksPerDay: number;
  private readonly auctionTicks: number;

  constructor(code: string, ticksPerMinute = TICKS_PER_TRADING_MINUTE, ticksPerDay = 14_400, auctionTicks = 0) {
    if (!Number.isSafeInteger(ticksPerMinute) || ticksPerMinute <= 0) {
      throw new RangeError("ticksPerMinute 必须是正整数");
    }
    if (!Number.isSafeInteger(ticksPerDay) || ticksPerDay <= 0) {
      throw new RangeError("ticksPerDay 必须是正整数");
    }
    if (!Number.isSafeInteger(auctionTicks) || auctionTicks < 0 || auctionTicks >= ticksPerDay) {
      throw new RangeError("auctionTicks 必须是小于 ticksPerDay 的非负整数");
    }
    this.code = code;
    this.ticksPerMinute = ticksPerMinute;
    this.ticksPerDay = ticksPerDay;
    this.auctionTicks = auctionTicks;
  }

  reset(): void {
    this.currentDay = null;
    this.currentMinute = null;
    this.minuteOpeningVolume = 0;
    this.lastDailyVolume = 0;
    this.lastTradePrice = null;
    this.previousMinutePrice = null;
    this.currentMinutePrice = null;
  }

  collect(events: EngineEvent[]): PricePoint[] {
    const byMinute = new Map<number, PricePoint>();

    for (const event of events) {
      if ("AuctionCompleted" in event && event.AuctionCompleted.code === this.code) {
        const auction = event.AuctionCompleted;
        if (auction.phase === "ClosingAuction") continue;
        if (!Number.isSafeInteger(auction.tick) || auction.tick <= 0) {
          throw new RangeError(`AuctionCompleted.tick 必须是正整数，股票 ${this.code} 收到 ${String(auction.tick)}`);
        }
        if (!Number.isSafeInteger(auction.matched_volume) || auction.matched_volume < 0) {
          throw new RangeError(`集合竞价成交量必须是非负安全整数，股票 ${this.code} 收到 ${String(auction.matched_volume)}`);
        }
        const auctionDay = Math.floor((auction.tick - 1) / this.ticksPerDay);
        if (this.currentDay !== auctionDay) this.reset();
        this.currentDay = auctionDay;
        this.currentMinute = null;
        this.minuteOpeningVolume = auction.matched_volume;
        this.lastDailyVolume = auction.matched_volume;
        this.currentMinutePrice = auction.clearing_price === null ? null : moneyToChartNumber(auction.clearing_price) / 100;
        this.lastTradePrice = null;
        continue;
      }
      if ("Trade" in event && event.Trade.code === this.code) {
        this.lastTradePrice = moneyToChartNumber(event.Trade.price) / 100;
        continue;
      }
      if (!("PriceTick" in event) || event.PriceTick.code !== this.code) continue;

      if (!Number.isSafeInteger(event.PriceTick.tick) || event.PriceTick.tick <= 0) {
        throw new RangeError(`PriceTick.tick 必须是正整数，股票 ${this.code} 收到 ${String(event.PriceTick.tick)}`);
      }
      const absoluteTick = event.PriceTick.tick;
      const day = Math.floor((absoluteTick - 1) / this.ticksPerDay);
      const dayTick = (absoluteTick - 1) % this.ticksPerDay;
      if (dayTick < this.auctionTicks) {
        throw new RangeError(`集合竞价阶段不应收到 PriceTick，股票 ${this.code} tick=${absoluteTick}`);
      }
      const minute = Math.floor((dayTick - this.auctionTicks) / this.ticksPerMinute);
      const dailyVolume = event.PriceTick.daily_candle.volume ?? 0;
      const value = moneyToChartNumber(event.PriceTick.last_price) / 100;
      const directionPrice = this.lastTradePrice ?? value;

      if (this.currentDay !== day) {
        this.reset();
        this.currentDay = day;
        this.currentMinute = minute;
        // 若在日中首次收到压缩采样，之前的累计量不能冒充当前分钟量。
        this.minuteOpeningVolume = minute === 0 ? 0 : dailyVolume;
      } else if (this.currentMinute !== minute) {
        this.previousMinutePrice = this.currentMinutePrice ?? this.previousMinutePrice;
        this.currentMinute = minute;
        this.minuteOpeningVolume = this.lastDailyVolume;
      }

      byMinute.set(minute, {
        time: minute,
        value,
        volume: Math.max(0, dailyVolume - this.minuteOpeningVolume),
        buy: this.previousMinutePrice === null ? dailyVolume > this.minuteOpeningVolume : directionPrice >= this.previousMinutePrice,
      });
      this.lastDailyVolume = dailyVolume;
      this.currentMinutePrice = value;
      this.lastTradePrice = null;
    }

    return [...byMinute.values()];
  }
}

/** 将引擎权威的集合竞价指示价和累计量聚合到固定的 6 秒细线槽。 */
export class AuctionPointCollector {
  private currentDay: number | null = null;
  private previousPrice: number | null = null;
  private readonly code: string;
  private readonly ticksPerMinute: number;
  private readonly ticksPerDay: number;
  private readonly auctionTicks: number;

  constructor(
    code: string,
    ticksPerMinute = TICKS_PER_TRADING_MINUTE,
    ticksPerDay = TOTAL_TICKS_PER_DAY,
    auctionTicks = CALL_AUCTION_TICKS,
  ) {
    if (!Number.isSafeInteger(ticksPerMinute) || ticksPerMinute <= 0) throw new RangeError("ticksPerMinute 必须是正整数");
    if (!Number.isSafeInteger(ticksPerDay) || ticksPerDay <= 0) throw new RangeError("ticksPerDay 必须是正整数");
    if (!Number.isSafeInteger(auctionTicks) || auctionTicks <= 0 || auctionTicks >= ticksPerDay) {
      throw new RangeError("auctionTicks 必须是小于 ticksPerDay 的正整数");
    }
    this.code = code;
    this.ticksPerMinute = ticksPerMinute;
    this.ticksPerDay = ticksPerDay;
    this.auctionTicks = auctionTicks;
  }

  reset(): void {
    this.currentDay = null;
    this.previousPrice = null;
  }

  collect(events: EngineEvent[]): AuctionPoint[] {
    const byMinute = new Map<number, AuctionPoint>();
    for (const event of events) {
      const data = "AuctionTick" in event
        ? event.AuctionTick
        : "AuctionCompleted" in event
          ? { ...event.AuctionCompleted, indicative_price: event.AuctionCompleted.clearing_price }
          : null;
      if (!data || data.code !== this.code) continue;
      // 收盘集合竞价的真实收盘价由日 K 表示；现有分时竞价区域只对应 09:15–09:25。
      // 显式忽略它，避免把 14:57 的指示价错误投影到开盘区域。
      if (data.phase === "ClosingAuction") continue;
      if (!Number.isSafeInteger(data.tick) || data.tick <= 0) {
        throw new RangeError(`竞价事件 tick 必须是正整数，股票 ${this.code} 收到 ${String(data.tick)}`);
      }
      const day = Math.floor((data.tick - 1) / this.ticksPerDay);
      const dayTick = (data.tick - 1) % this.ticksPerDay;
      const auctionEntryTicks = this.auctionTicks - Math.floor(this.auctionTicks / 3);
      if (dayTick >= auctionEntryTicks) {
        throw new RangeError(`竞价事件超出开盘集合竞价阶段，股票 ${this.code} tick=${data.tick}`);
      }
      if (this.currentDay !== day) {
        this.currentDay = day;
        this.previousPrice = null;
      }
      const value = data.indicative_price === null ? null : moneyToChartNumber(data.indicative_price) / 100;
      const ticksPerLine = this.ticksPerMinute / AUCTION_VOLUME_LINES_PER_MINUTE;
      const lineSlot = Math.min(Math.ceil(this.auctionTicks / ticksPerLine) - 1, Math.floor(dayTick / ticksPerLine));
      byMinute.set(lineSlot, {
        time: lineSlot,
        value,
        volume: data.matched_volume,
        buy: value === null ? false : this.previousPrice === null || value >= this.previousPrice,
      });
      if (value !== null) this.previousPrice = value;
    }
    return [...byMinute.values()].sort((left, right) => left.time - right.time);
  }
}

/** 将同一分钟的实时更新原位替换，避免一秒一个点把横轴挤满。 */
export function mergeMinutePoints<T extends { time: number }>(history: readonly T[], incoming: readonly T[]): T[] {
  const merged = new Map(history.map((point) => [point.time, point]));
  for (const point of incoming) merged.set(point.time, point);
  return [...merged.values()].sort((left, right) => left.time - right.time);
}

/** 批次跨过多个日界时，分时只消费最后一个日界之后的当前交易日事件。 */
export function currentTradingDayEvents(events: EngineEvent[]): EngineEvent[] {
  let boundary = -1;
  events.forEach((event, index) => { if ("DayBoundary" in event) boundary = index; });
  return boundary < 0 ? events : events.slice(boundary + 1);
}
