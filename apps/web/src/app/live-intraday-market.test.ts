import assert from "node:assert/strict";
import { test } from "vitest";
import { readLiveIntraday } from "./live-intraday-market.ts";
import { IntradayFeed } from "./intraday-feed.ts";
import { setSnapshot, store } from "../store/store.ts";
import { DEFAULT_TRADING_TIMELINE } from "../components/trading-timeline.ts";
import type { CodedSnapshot } from "../host/protocol/stock-identity.ts";

const snapshot = { tick: 960, seq: 1, day: 0, phase: "Continuous", markets: { "600101": { last_price: "1010", last_close: "1000", best_bid: null, best_ask: null, bids: [], asks: [] } }, accounts: {}, daily_candles: {}, active_daily_candles: {} } as unknown as CodedSnapshot;
const none = () => ({});

test("优先读取同证券的行情帧；行情帧属于别的证券或未发布时用同证券已提交序列，不画别的证券", { timeout: 10000 }, () => {
  store.dispatch(setSnapshot(snapshot));
  const feed = new IntradayFeed();
  const committed = { minutePoints: [{ time: 0, value: 10 }], auctionPoints: [] };
  assert.equal(readLiveIntraday(store.getState, feed, "600101", DEFAULT_TRADING_TIMELINE, none, committed).projection.visiblePoints.length, 1);
  feed.publish("002156", [{ time: 0, value: 20 }, { time: 1, value: 21 }], []);
  assert.equal(readLiveIntraday(store.getState, feed, "600101", DEFAULT_TRADING_TIMELINE, none, committed).projection.visiblePoints[0]!.value, 10);
  feed.publish("600101", [{ time: 0, value: 10.2 }, { time: 1, value: 10.3 }], []);
  const live = readLiveIntraday(store.getState, feed, "600101", DEFAULT_TRADING_TIMELINE, none, committed, "latest-minute");
  assert.equal(live.projection.visiblePoints.length, 2);
  assert.equal(live.lastClose, "1000");
});

test("权威快照缺少该证券时显式失败", { timeout: 10000 }, () => {
  store.dispatch(setSnapshot(snapshot));
  assert.throws(() => readLiveIntraday(store.getState, new IntradayFeed(), "300260", DEFAULT_TRADING_TIMELINE, none, { minutePoints: [], auctionPoints: [] }), /缺少 300260/);
});
