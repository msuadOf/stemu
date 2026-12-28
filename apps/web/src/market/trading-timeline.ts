import { DEFAULT_SETUP, AUCTION_VOLUME_LINES_PER_MINUTE, CALL_AUCTION_ENTRY_MINUTES } from "../config/defaults.ts";
import type { SessionSetup } from "../types/engine.ts";

export type TradingTiming = Pick<SessionSetup, "ticks_per_day" | "auction_ticks" | "closing_auction_ticks"> & {
  readonly day_start_tick?: number;
};

/** 与 engine `observation::GAME_INTRADAY_MINUTES_PER_DAY` 同一游戏盘中分钟轴。 */
const GAME_INTRADAY_MINUTES_PER_DAY = 240;

/** 仅换算展示坐标；交易阶段、撮合及存档中的 tick 仍由 engine 决定。 */
export class TradingTimeline {
  readonly ticksPerDay: number;
  readonly openingTicks: number;
  readonly closingTicks: number;
  readonly auctionEntryTicks: number;
  readonly dayStartTick: number;
  readonly customized: boolean;
  readonly displayNote: string | null;

  constructor(timing: TradingTiming = DEFAULT_SETUP) {
    const { ticks_per_day: total, auction_ticks: opening, closing_auction_ticks: closing, day_start_tick: dayStart = 0 } = timing;
    if (!Number.isSafeInteger(total) || !Number.isSafeInteger(opening) || !Number.isSafeInteger(closing)
      || !Number.isSafeInteger(dayStart) || dayStart < 0
      || total <= 0 || opening < 0 || closing < 0 || opening >= total || closing >= total - opening) {
      throw new RangeError("交易日必须包含连续竞价 tick，开盘及收盘窗口不能覆盖整个交易日");
    }
    this.ticksPerDay = total;
    this.openingTicks = opening;
    this.closingTicks = closing;
    this.auctionEntryTicks = opening - Math.floor(opening / 3);
    this.dayStartTick = dayStart;
    this.customized = total !== DEFAULT_SETUP.ticks_per_day || opening !== DEFAULT_SETUP.auction_ticks || closing !== DEFAULT_SETUP.closing_auction_ticks;
    const notes = ["自定义交易日时间映射（简化），整数 tick 可使阶段边界粗化"];
    if (opening === 0) notes.push("无开盘集合竞价及 PreOpen");
    else if (opening === this.auctionEntryTicks) notes.push("无独立 PreOpen");
    if (closing === 0) notes.push("无收盘集合竞价");
    this.displayNote = this.customized ? notes.join("；") : null;
    Object.freeze(this);
  }

  eventDay(tick: number): number {
    const raw = this.eventOffset(tick);
    if (this.dayStartTick > 0 && raw >= this.dayStartTick) {
      return Math.floor((raw - this.dayStartTick) / this.ticksPerDay);
    }
    return Math.floor(raw / this.ticksPerDay);
  }

  auctionSlot(tick: number, completed = false): number {
    const offset = this.eventDayOffset(tick);
    if (offset >= this.auctionEntryTicks) throw new RangeError(`竞价 tick ${tick} 超出开盘集合竞价窗口`);
    const count = CALL_AUCTION_ENTRY_MINUTES * AUCTION_VOLUME_LINES_PER_MINUTE;
    return completed ? count - 1 : scale(offset, count, this.auctionEntryTicks);
  }

  minuteSlot(tick: number): number {
    const offset = this.eventDayOffset(tick);
    if (offset < this.openingTicks) throw new RangeError(`连续竞价 tick ${tick} 尚未结束开盘窗口`);
    return Math.floor(this.tradingSecond(offset) / 60);
  }

  /** 当前连续竞价成交的墙钟分钟（570..=690 / 780..=900），与 engine
   *  `MinuteBarFact.minute_of_day` 及 `protocol::continuous_minute_of_day`
   *  同一整数比例映射（tick 覆盖区间的首分钟）。
   *  开盘竞价窗口、收盘竞价窗口及 tick 0 返回 null。默认含收盘竞价窗口的
   *  局，下一日开盘 tick 也返回 null；无收盘窗口时，当日末 tick 仍是连续窗
   *  最后一拍（tradeTime 为 15:00），返回该拍覆盖区间的首分钟，不是 null。
   *  调用方不得把 0..239 的游戏桶索引当作该值——分钟面板会用它匹配真实
   *  分钟键并在 09:30 显示观察时刻。 */
  currentMinuteOfDay(tick: number): number | null {
    if (!Number.isSafeInteger(tick) || tick < 0) throw new RangeError(`游戏 tick 必须是非负安全整数，收到 ${tick}`);
    if (tick === 0) return null;
    const dayOffset = this.eventDayOffset(tick);
    const continuousTicks = this.ticksPerDay - this.openingTicks - this.closingTicks;
    const continuousTick = dayOffset - this.openingTicks;
    if (continuousTick < 0 || continuousTick >= continuousTicks) return null;
    const slot = Number(BigInt(continuousTick) * BigInt(GAME_INTRADAY_MINUTES_PER_DAY) / BigInt(continuousTicks));
    return slot < GAME_INTRADAY_MINUTES_PER_DAY / 2
      ? 570 + slot
      : 780 + (slot - GAME_INTRADAY_MINUTES_PER_DAY / 2);
  }

  clock(tick: number): string {
    if (!Number.isSafeInteger(tick) || tick < 0) throw new RangeError(`游戏 tick 必须是非负安全整数，收到 ${tick}`);
    const offset = this.dayStartTick > 0 && tick >= this.dayStartTick
      ? (tick - this.dayStartTick) % this.ticksPerDay
      : tick % this.ticksPerDay;
    return this.formatOffset(offset, false);
  }

  tradeTime(tick: number | undefined): string {
    if (tick === undefined) return "成交时间缺失";
    const offset = this.eventDayOffset(tick) + 1;
    return this.formatOffset(offset, true);
  }

  private eventDayOffset(tick: number): number {
    const raw = this.eventOffset(tick);
    if (this.dayStartTick > 0 && raw >= this.dayStartTick) {
      return (raw - this.dayStartTick) % this.ticksPerDay;
    }
    return raw % this.ticksPerDay;
  }

  private eventOffset(tick: number): number {
    if (!Number.isSafeInteger(tick) || tick <= 0) throw new RangeError(`行情事件 tick 必须是正安全整数，收到 ${tick}`);
    return tick - 1;
  }

  private tradingSecond(offset: number): number {
    const continuousTicks = this.ticksPerDay - this.openingTicks - this.closingTicks;
    const continuousSeconds = this.closingTicks > 0 ? 237 * 60 : 240 * 60;
    if (this.closingTicks === 0 || offset < this.ticksPerDay - this.closingTicks) {
      return scale(offset - this.openingTicks, continuousSeconds, continuousTicks);
    }
    return continuousSeconds + scale(offset - (this.ticksPerDay - this.closingTicks), 3 * 60, this.closingTicks);
  }

  private formatOffset(offset: number, trade: boolean): string {
    let seconds: number;
    if (offset < this.openingTicks || (trade && offset === this.openingTicks && this.openingTicks > 0)) {
      // 与 engine observation_civil_instant 一致；非三整除时阶段边界由整数 tick 粗化。
      const openingSecond = scale(offset, 15 * 60, this.openingTicks);
      seconds = 9 * 3600 + 15 * 60 + openingSecond;
    } else {
      const continuous = this.tradingSecond(offset);
      const morning = trade ? continuous <= 7200 : continuous < 7200;
      seconds = morning ? 9 * 3600 + 30 * 60 + continuous : 13 * 3600 + continuous - 7200;
    }
    return [Math.floor(seconds / 3600), Math.floor(seconds % 3600 / 60), seconds % 60]
      .map(value => String(value).padStart(2, "0")).join(":");
  }
}

/** 整数比值避免自定义长窗口在阶段边界产生浮点舍入漂移。 */
function scale(offset: number, seconds: number, ticks: number): number {
  if (ticks <= 0) throw new RangeError("不能换算长度为零的交易窗口");
  return Number(BigInt(offset) * BigInt(seconds) / BigInt(ticks));
}

export const DEFAULT_TRADING_TIMELINE = new TradingTimeline();
