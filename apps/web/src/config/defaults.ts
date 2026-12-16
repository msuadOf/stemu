/**
 * 默认 SessionSetup。
 *
 * 与 engine 的 GameConfig.proposed_defaults 对齐的取值，加上 5 只预设股票、NPC 配额、
 * 策略参数、开局自然日与模拟政策身份。金额一律为「分」。
 */
import type { SessionSetup, StockExchange, StockSpec } from "../types/engine";

export interface StockMeta {
  code: string;
  name: string;
}

/** 游戏世界时间：一个 tick 等于一秒；分时图按 60 tick（一分钟）聚合。 */
export const TICKS_PER_TRADING_MINUTE = 60;
export const TRADING_MINUTES_PER_DAY = 240;
export const CALL_AUCTION_ENTRY_MINUTES = 10;
export const PREOPEN_MINUTES = 5;
export const OPENING_WINDOW_MINUTES = CALL_AUCTION_ENTRY_MINUTES + PREOPEN_MINUTES;
export const CLOSING_AUCTION_MINUTES = 3;
export const AUCTION_VOLUME_LINES_PER_MINUTE = 10;
/** 既有引擎契约名；覆盖竞价申报期与 PreOpen 完整开盘窗口。 */
export const CALL_AUCTION_TICKS = OPENING_WINDOW_MINUTES * TICKS_PER_TRADING_MINUTE;
export const CLOSING_AUCTION_TICKS = CLOSING_AUCTION_MINUTES * TICKS_PER_TRADING_MINUTE;
export const TOTAL_TICKS_PER_DAY = CALL_AUCTION_TICKS + TRADING_MINUTES_PER_DAY * TICKS_PER_TRADING_MINUTE;

/** 代码 → 中文名 映射，仅用于 UI 显示（engine 不感知名字）。 */
export const STOCK_NAMES: Record<string, string> = {
  "600101": "稳健实业",
  "002156": "芯片科技",
  "300260": "短线题材",
  "600610": "人气妖股",
  "000812": "ST低价股",
  "510300": "全市场宽基ETF",
};

/** UI 用的代码顺序与元数据。 */
export const STOCK_LIST: StockMeta[] = [
  { code: "600101", name: "稳健实业" },
  { code: "002156", name: "芯片科技" },
  { code: "300260", name: "短线题材" },
  { code: "600610", name: "人气妖股" },
  { code: "000812", name: "ST低价股" },
];

const STOCK_SPECS: StockSpec[] = [
  // 稳健实业 11.20 元 / 涨跌停 10%
  mkSpec("600101", "Shanghai", "1120", "MainBoard", "8928571429", 3_571_428_571),
  // 芯片科技 27.35 元 / 涨跌停 10%
  mkSpec("002156", "Shenzhen", "2735", "MainBoard", "2925045704", 2_047_531_993),
  // 创业板股票 36.80 元 / 涨跌停 20%
  mkSpec("300260", "Shenzhen", "3680", "ChiNext", "815217391", 611_413_043),
  // 人气妖股 7.55 元 / 涨跌停 10%
  mkSpec("600610", "Shanghai", "755", "MainBoard", "1059602649", 847_682_119),
  // ST低价股 2.85 元 / 2026-07-06 起主板风险警示股票涨跌停 10%
  mkSpec("000812", "Shenzhen", "285", "StMainBoard", "1052631579", 842_105_263),
];

/** 构造单只股票的 StockSpec，tick 取最小价位 1 分。 */
function mkSpec(
  code: string,
  exchange: StockExchange,
  initialPrice: string,
  category: StockSpec["category"],
  totalShares: string,
  floatShares: number,
): StockSpec {
  const limitPct = category === "ChiNext" ? 0.20 : 0.10;
  return {
    code,
    exchange,
    initial_price: initialPrice,
    category,
    limit_pct: limitPct,
    tick: "1",
    total_shares: totalShares,
    float_shares: floatShares,
  };
}

export const DEFAULT_SETUP: SessionSetup = {
  stocks: STOCK_SPECS,
  npcs: {
    retail_count: 20_000,
    inst_count: 25,
    hot_count: 6,
    // 散户现金基准 200 万元（分），使开局散户整体仓位处于 ~45%–50% 的健康半仓水平，
    // 避免开局即 ~80% 重仓缺现金导致下跌时无力抄底、只能连锁止损。
    retail_cash_median: "200000000",
  },
  config: {
    commission_rate: 0.00025,
    commission_min: "500",
    stamp_tax_rate: 0.0005,
    default_limit: 0.10,
    st_limit: 0.10,
    price_cage_enabled: false,
    lot_size: 100,
    starting_cash: "1000000000000",
  },
  strategy_params: {
    // 三个数量字段是群体中心；基准不少于一手时，每个 NPC 在 60%–140% 内采样一次整手规模。
    // 散户基准 2000 股（20 手，耐心拆 1/4 为 5 手），机构 50000 股（500 手），游资 30000 股（300 手），
    // 避免单笔机构巨单瞬间扫穿薄盘口并保证健康的日内换手率。
    retail: { arrival_rate: 0.55, order_size_mean: 2_000, chase_prob: 0.4 },
    // 大账户每次仍只提交合法的子单；库存和现金属于各自账户，不是聚合成交量。
    inst: { margin: 0.02, order_size: 50_000 },
    hot: { lookback: 20, trend_threshold: 0.03, order_size: 30_000 },
  },
  // 09:15–09:25 集合竞价申报、09:25–09:30 盘前静默、09:30–14:57 连续竞价、
  // 14:57–15:00 收盘集合竞价；一个 tick 为一秒。
  ticks_per_day: TOTAL_TICKS_PER_DAY,
  auction_ticks: CALL_AUCTION_TICKS,
  closing_auction_ticks: CLOSING_AUCTION_TICKS,
  history_len: 20,
  t1_enabled: true,
  float_allocation: {
    between_kinds: { Percentage: { retail: 0.45, inst: 0.53, hot: 0.02 } },
    within_kind: "Random",
  },
  start_date: "2030-01-01",
  simulation_policy_id: "a-share-simulation",
  runtime_sync_policy: "every_tick",
};

/** 会话随机种子。 */
export const DEFAULT_SEED = 42n;
