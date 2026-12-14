import assert from "node:assert/strict";
import { test } from "vitest";
import { IntradayFeed, intradayStructureKey } from "./intraday-feed.ts";

const p = (time: number, value: number) => ({ time, value, volume: 100 });

test("同一分钟内价格变化通知订阅者但不算结构变化；新分钟、新竞价点、换股算结构变化", { timeout: 10000 }, () => {
  const feed = new IntradayFeed();
  let notified = 0;
  const off = feed.subscribe(() => { notified += 1; });
  assert.equal(feed.publish("600101", [p(0, 10)], []), true);
  assert.equal(feed.publish("600101", [p(0, 10.1)], []), false);
  assert.equal(feed.current().minutePoints[0]!.value, 10.1);
  assert.equal(feed.publish("600101", [p(0, 10.1), p(1, 10.2)], []), true);
  assert.equal(feed.publish("600101", [p(0, 10.1), p(1, 10.2)], [{ time: 0, value: 10, volume: 1, buy: true }]), true);
  assert.equal(feed.publish("002156", [], []), true);
  assert.equal(notified, 5);
  assert.equal(feed.current().revision, 5);
  off();
  feed.publish("600101", [], []);
  assert.equal(notified, 5);
});

test("同一引用重复发布不通知、不递增版本；空代码显式失败", { timeout: 10000 }, () => {
  const feed = new IntradayFeed();
  const points = [p(0, 10)];
  feed.publish("600101", points, []);
  let notified = 0;
  feed.subscribe(() => { notified += 1; });
  assert.equal(feed.publish("600101", points, feed.current().auctionPoints), false);
  assert.equal(notified, 0);
  assert.equal(feed.current().revision, 1);
  assert.throws(() => feed.publish("", [], []), /证券代码/);
  assert.equal(intradayStructureKey({ code: "600101", minutePoints: points, auctionPoints: [] }), "600101|1|0|0");
});
