import assert from "node:assert/strict";
import { test } from "vitest";
import { parseSnapshotRaw } from "./parse.ts";
import { tradingSecond } from "../../app/quick-trading.ts";
import { TradingTimeline } from "../../components/trading-timeline.ts";
import { DEFAULT_SETUP } from "../../config/defaults.ts";

test("Snapshot 协议解析支持 day_timing 与次日预约 pending_next_day", { timeout: 10000 }, () => {
  const raw = {
    seq: 20,
    tick: 20,
    day: 1,
    phase: "CallAuction",
    mirror_origin: {
      authority_epoch: 1,
      install_sequence: 1,
      source_tick: 20,
      source_generation: 0,
      day_end_stage: "tick",
      non_tick_revision: 0,
      mirror_phase: "CallAuction",
    },
    markets: {},
    accounts: {},
    daily_candles: {},
    active_daily_candles: {},
    day_timing: {
      day_start_tick: 20,
      ticks_per_day: 1530,
      auction_ticks: 90,
      closing_auction_ticks: 18,
      pending_next_day: {
        ticks_per_day: 255,
        auction_ticks: 15,
        closing_auction_ticks: 3,
      },
    },
  };
  const parsed = parseSnapshotRaw(raw);
  assert.equal(parsed.day_timing?.day_start_tick, 20);
  assert.equal(parsed.day_timing?.ticks_per_day, 1530);
  assert.equal(parsed.day_timing?.pending_next_day?.ticks_per_day, 255);
});

test("tradingSecond 跨日切换步长后按 day_start_tick 与 day 精确换算游戏秒", { timeout: 10000 }, () => {
  // 第 1 日为 1m/tick（255 ticks），第 2 日切为 10s/tick（1530 ticks），day_start_tick = 255
  const day2Setup = {
    ...DEFAULT_SETUP,
    ticks_per_day: 1530,
    auction_ticks: 90,
    closing_auction_ticks: 18,
  };
  const atDay2Open = tradingSecond(255, day2Setup, 255, 1);
  const atDay2ContinuousStart = tradingSecond(255 + 90, day2Setup, 255, 1);
  // 第 2 日开盘为 15300 秒（900 + 14220 + 180），连续竞价起点再加 900 秒
  assert.equal(atDay2Open, 15_300);
  assert.equal(atDay2ContinuousStart, 16_200);
});

test("TradingTimeline 跨日切换步长后按 day_start_tick 对齐 09:15 开盘与 09:30 连续竞价", { timeout: 10000 }, () => {
  const timeline = new TradingTimeline({
    ticks_per_day: 1530,
    auction_ticks: 90,
    closing_auction_ticks: 18,
    day_start_tick: 255,
  });
  assert.equal(timeline.clock(255), "09:15:00");
  assert.equal(timeline.clock(255 + 90), "09:30:00");
  assert.equal(timeline.currentMinuteOfDay(255 + 91), 570);
});
