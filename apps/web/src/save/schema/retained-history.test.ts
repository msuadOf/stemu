import assert from "node:assert/strict"
import { test } from "vitest";
import { parseActiveMinuteBars, parseMinuteBars, parsePersonalTradeConfirmations, parseReceiptWatermark, parseRetainedHistory, validateRetainedHistoryCandles } from "./retained-history.ts"

const bar = { minute_of_day: 570, phase: "Continuous" as const, open: "1000", high: "1000", low: "1000", close: "1000", volume_shares: "100", turnover_cents: "100000", trade_count: "1" }
// B2 wire：证券以数值 StockId 键（"0"），最小变动单位经根层从 setup 推导。
const stock = { id: "0", tick: "1" }
const config = { auction_ticks: 0, closing_auction_ticks: 0 }

test("分钟事实严格保留规范金额、股数、时段与价格单位", { timeout: 10000 }, () => {
  assert.deepEqual(parseMinuteBars([bar], "bars", stock, config), [bar])
  for (const patch of [{ volume_shares: "01" }, { trade_count: 1 }, { turnover_cents: "340282366920938463463374607431768211456" }, { minute_of_day: 690 }, { phase: "OpenAuction", minute_of_day: 565 }, { low: "1001" }, { turnover_cents: "99999" }, { maker: "1" }]) assert.throws(() => parseMinuteBars([{ ...bar, ...patch }], "bars", stock, config))
  assert.throws(() => parseMinuteBars([bar, bar], "bars", stock, config), /乱序|重复/)
  assert.throws(() => parseMinuteBars([{ ...bar, open: "1001", high: "1001", close: "1001", turnover_cents: "100100" }], "bars", { ...stock, tick: "5" }, config), /变动单位/)
  assert.throws(() => parseMinuteBars([{ ...bar, minute_of_day: 898 }], "bars", stock, { ...config, closing_auction_ticks: 1 }), /竞价配置/)
})

test("完整日终历史覆盖每个自然日和精确证券集合（trading 布尔词表）", { timeout: 10000 }, () => {
  const days = [{ date: "2030-01-02", securities: { "0": { trading: true, bars: [bar] } } }, { date: "2030-01-03", securities: { "0": { trading: false, bars: [] } } }]
  const context = { stocks: [stock], ...config, start_date: "2030-01-02", settled_through: "2030-01-03" }
  assert.deepEqual(parseRetainedHistory(days, context), days)
  for (const changed of [undefined, [], days.slice(1), [...days, days[1]], [{ ...days[0], securities: {} }, days[1]], [{ ...days[0], date: "2030-01-01" }, days[1]], [days[0], { ...days[1], securities: { "0": { trading: false, bars: [bar] } } }]]) assert.throws(() => parseRetainedHistory(changed, context))
  assert.deepEqual(parseRetainedHistory([], { ...context, settled_through: null }), [])
  // 旧 status 字符串词表不再接受（B2 重建为 trading 布尔）。
  assert.throws(() => parseRetainedHistory([{ date: "2030-01-02", securities: { "0": { status: "Trading", bars: [] } } }], context))
})

test("活动分钟按 StockId 键收存（日结清空=空数组合法，bars 永为真实稀疏事实）", { timeout: 10000 }, () => {
  assert.deepEqual(parseActiveMinuteBars({}, "market_minute_bars"), {})
  assert.deepEqual(parseActiveMinuteBars({ "0": [] }, "market_minute_bars", [stock], config), { "0": [] })
  assert.deepEqual(parseActiveMinuteBars({ "0": [bar] }, "market_minute_bars", [stock], config), { "0": [bar] })
  assert.throws(() => parseActiveMinuteBars(undefined, "market_minute_bars"))
  assert.throws(() => parseActiveMinuteBars({ "600000": [bar] }, "market_minute_bars", [stock], config), /证券不存在/)
  assert.throws(() => parseActiveMinuteBars({ "600-00": [bar] }, "market_minute_bars", [stock], config), /数值 StockId/)
  assert.throws(() => parseActiveMinuteBars({ "9": [bar] }, "market_minute_bars", [stock], config), /证券不存在/)
})

test("兼容读取：旧存档归档分钟存在时仍逐项校验", { timeout: 10000 }, () => {
  const days = parseRetainedHistory([{ date: "2030-01-02", securities: { "0": { trading: true, bars: [bar] } } }], { stocks: [stock], ...config, start_date: "2030-01-02", settled_through: "2030-01-02" })
  const candle = { time: Date.parse("2030-01-02T00:00:00Z") / 1000, open: "1000", high: "1000", low: "1000", close: "1000", volume: 100, trade_stats: { turnover_cents: "100000", trade_count: 1 } }
  validateRetainedHistoryCandles(days, { "0": [candle] })
  assert.throws(() => validateRetainedHistoryCandles(days, {}), /缺少/)
  assert.throws(() => validateRetainedHistoryCandles(days, { "0": [{ ...candle, volume: 101 }] }), /累计量价/)
  assert.throws(() => validateRetainedHistoryCandles(days, { "0": [{ ...candle, high: "1001" }] }), /OHLC/)
  const closed = [{ date: "2030-01-02", securities: { "0": { trading: false, bars: [] } } }]
  assert.throws(() => validateRetainedHistoryCandles(closed, { "0": [candle] }), /休市/)
})

test("零成交开市与闰日连续覆盖不裁剪且不生成分钟", { timeout: 10000 }, () => {
  const dates = ["2032-02-28", "2032-02-29", "2032-03-01"]
  const days = parseRetainedHistory(dates.map((date) => ({ date, securities: { "0": { trading: true, bars: [] } } })), { stocks: [stock], ...config, start_date: dates[0]!, settled_through: dates[2]! })
  assert.deepEqual(days.map((day) => day.date), dates)
  const candles = dates.map((date) => ({ time: Date.parse(`${date}T00:00:00Z`) / 1000, open: "1000", high: "1000", low: "1000", close: "1000", volume: 0, trade_stats: { turnover_cents: "0", trade_count: 0 } }))
  validateRetainedHistoryCandles(days, { "0": candles })
  assert.ok(days.every((day) => day.securities["0"]!.bars.length === 0))
})

test("receipt 日志按账户收存且严格递增，水位必须超过最大已发 id", { timeout: 10000 }, () => {
  const row = { receipt_id: "7", civil_date: "2030-01-02", stock: 0, side: "Buy" as const, price_cents: "1000", quantity_shares: 100, gross_cents: "100000", actual_fees: { commission: "500", stamp_tax: "0", transfer_fee: "1" } }
  const log = { "0": [row] }
  assert.deepEqual(parsePersonalTradeConfirmations(log), log)
  assert.throws(() => parsePersonalTradeConfirmations({ "0": [row, row] }), /严格递增/)
  assert.throws(() => parsePersonalTradeConfirmations({ "0": [{ ...row, price_cents: "999" }] }), /成交价、成交量与成交额不一致/)
  for (const stock of ["0", -1, 0.5, 4294967296]) assert.throws(() => parsePersonalTradeConfirmations({ "0": [{ ...row, stock }] }), /stock/)
  assert.equal(parseReceiptWatermark(8, log), 8)
  assert.equal(parseReceiptWatermark(0, {}), 0)
  assert.throws(() => parseReceiptWatermark(7, log), /超过最大已发/)
  assert.throws(() => parseReceiptWatermark(-1, log))
})

test("新存档仅写入已结算日K，真实成交不依赖分钟字段", { timeout: 10000 }, () => {
  const days = parseRetainedHistory([{ date: "2030-01-02", securities: { "0": { trading: true, bars: [] } } }], { stocks: [stock], ...config, start_date: "2030-01-02", settled_through: "2030-01-02" });
  const candle = { time: Date.parse("2030-01-02T00:00:00Z") / 1000, open: "1000", high: "1100", low: "950", close: "1050", volume: 150, trade_stats: { turnover_cents: "155000", trade_count: 3 } };
  assert.doesNotThrow(() => validateRetainedHistoryCandles(days, { "0": [candle] }));
  assert.throws(() => validateRetainedHistoryCandles(days, { "0": [{ ...candle, trade_stats: { turnover_cents: "0", trade_count: 0 } }] }), /日K成交统计/);
  assert.throws(() => validateRetainedHistoryCandles(days, { "0": [{ ...candle, high: "999" }] }), /日K.*OHLC/);
});
