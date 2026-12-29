import { SETUP_COMPANY_OPTION_KEYS, parseSetupCompanyOptions } from "./setup-company-options.ts"
import { money as parseCanonicalMoney } from "./primitives.ts"
import { candleDate } from "../../utils/candle-date.ts"
import type {
  EtfConstituentWeight,
  EtfMarketConfig,
  FloatAllocation,
  SessionSetup,
  StabilizationFundConfig,
} from "../../types/engine"
import type { DailyCandle } from "../../types/generated/DailyCandle"
import type { MarketSnap } from "../../types/generated/MarketSnap"
import { parseCompanyOperationsConfig } from "./company/operations.ts"
import { parseGroups } from "./company/groups.ts"
import { SaveSchemaError, array, boolean, civilDate, decimal, exact, finite, integer, map, nullable, oneOf, record, safeIntegerKey, string } from "./primitives.ts"

const RUNTIME_SYNC_POLICIES = ["every_tick", "day_end", "on_demand"] as const

const exchange = ["Shanghai", "Shenzhen"] as const
const category = ["MainBoard", "StMainBoard", "ChiNext", "BroadMarketEtf"] as const
const phase = ["CallAuction", "PreOpen", "ClosingAuction", "Continuous"] as const

/** 存档 wire 的股票 map 键：数值 StockId 的 JSON 字符串形态（ADR 0041）。 */
function stockIdKey(value: string, path: string): void {
  if (!/^(0|[1-9]\d*)$/.test(value)) throw new Error(`存档 ${path} 必须是数值 StockId 的规范十进制字符串形态`)
}

/** setup.stocks[].code 保持人类可读 A 股代码串（非 StockId），仅做非空校验。 */
function stockCode(value: string, path: string): void {
  if (value.length === 0) throw new Error(`存档 ${path} 股票代码不能为空`)
}

function money(value: unknown, path: string): string {
  return parseCanonicalMoney(value, path)
}

function stock(value: unknown, path: string): SessionSetup["stocks"][number] {
  const parsed = record(value, path)
  exact(parsed, ["code", "exchange", "initial_price", "category", "limit_pct", "tick", "total_shares", "float_shares"], path)
  const code = string(parsed.code, `${path}.code`)
  stockCode(code, `${path}.code`)
  return {
    code,
    exchange: oneOf(parsed.exchange, `${path}.exchange`, exchange),
    initial_price: money(parsed.initial_price, `${path}.initial_price`),
    category: oneOf(parsed.category, `${path}.category`, category),
    limit_pct: finite(parsed.limit_pct, `${path}.limit_pct`),
    tick: money(parsed.tick, `${path}.tick`),
    total_shares: decimal(parsed.total_shares, `${path}.total_shares`),
    float_shares: integer(parsed.float_shares, `${path}.float_shares`, 0),
  }
}

function floatAllocation(value: unknown, path: string): FloatAllocation {
  const parsed = record(value, path)
  exact(parsed, ["between_kinds", "within_kind"], path)
  let betweenKinds: FloatAllocation["between_kinds"]
  if (parsed.between_kinds === "Random") {
    betweenKinds = parsed.between_kinds
  } else {
    const percentage = record(parsed.between_kinds, `${path}.between_kinds`)
    exact(percentage, ["Percentage"], `${path}.between_kinds`)
    const weights = record(percentage.Percentage, `${path}.between_kinds.Percentage`)
    exact(weights, ["retail", "inst", "hot"], `${path}.between_kinds.Percentage`)
    betweenKinds = { Percentage: {
      retail: finite(weights.retail, `${path}.between_kinds.Percentage.retail`),
      inst: finite(weights.inst, `${path}.between_kinds.Percentage.inst`),
      hot: finite(weights.hot, `${path}.between_kinds.Percentage.hot`),
    } }
  }
  const withinKind = oneOf(parsed.within_kind, `${path}.within_kind`, ["Random", "EqualPercentage"] as const)
  return { between_kinds: betweenKinds, within_kind: withinKind }
}

const STABILIZATION_PRESETS = ["Mild", "Standard", "Strong", "Custom"] as const
const STABILIZATION_INVENTORY_POLICIES = ["CounterCyclicalHoldCash", "RebalanceToTarget"] as const

const LEGACY_ETF_MARKET_MAKER_KEYS = ["half_spread_bp", "quote_order_qty", "inventory_skew_bp", "market_maker_initial_cash", "market_maker_initial_etf_shares"] as const

export function parseEtfMarketConfig(value: unknown, path: string): EtfMarketConfig {
  const parsed = record(value, path)
  // 旧存档含已移除的做市商库存/资金/报价字段（half_spread_bp、quote_order_qty、inventory_skew_bp、
  // market_maker_initial_cash、market_maker_initial_etf_shares）：允许其存在但完全不读取，不拒绝也不迁移；
  // 新存档不含这些字段也必须正常通过。
  const presentLegacy = LEGACY_ETF_MARKET_MAKER_KEYS.filter((key) => Object.hasOwn(parsed, key))
  exact(parsed, ["etf_code", "constituents", "hedging_enabled", ...presentLegacy], path)
  const constituents: EtfConstituentWeight[] = array(parsed.constituents, `${path}.constituents`).map((item, index) => {
    const entry = record(item, `${path}.constituents[${index}]`)
    exact(entry, ["code", "weight_bp"], `${path}.constituents[${index}]`)
    return {
      code: string(entry.code, `${path}.constituents[${index}].code`),
      weight_bp: integer(entry.weight_bp, `${path}.constituents[${index}].weight_bp`, 0),
    }
  })
  return {
    etf_code: string(parsed.etf_code, `${path}.etf_code`),
    constituents,
    hedging_enabled: boolean(parsed.hedging_enabled, `${path}.hedging_enabled`),
  }
}

function parseStabilizationFundConfig(value: unknown, path: string): StabilizationFundConfig {
  const parsed = record(value, path)
  exact(parsed, ["target_code", "initial_cash", "initial_shares", "preset", "inventory_policy", "target_shares", "intraday_drop_trigger_bp", "anchor_drop_trigger_bp", "intraday_surge_trigger_bp", "anchor_surge_trigger_bp", "hysteresis_exit_bp", "max_daily_budget_bp", "protect_cost_on_sell", ...("unlimited_cash" in parsed ? ["unlimited_cash"] : [])], path)
  return {
    target_code: string(parsed.target_code, `${path}.target_code`),
    initial_cash: money(parsed.initial_cash, `${path}.initial_cash`),
    initial_shares: integer(parsed.initial_shares, `${path}.initial_shares`, 0),
    preset: oneOf(parsed.preset, `${path}.preset`, STABILIZATION_PRESETS),
    inventory_policy: oneOf(parsed.inventory_policy, `${path}.inventory_policy`, STABILIZATION_INVENTORY_POLICIES),
    target_shares: integer(parsed.target_shares, `${path}.target_shares`, 0),
    intraday_drop_trigger_bp: integer(parsed.intraday_drop_trigger_bp, `${path}.intraday_drop_trigger_bp`),
    anchor_drop_trigger_bp: integer(parsed.anchor_drop_trigger_bp, `${path}.anchor_drop_trigger_bp`),
    intraday_surge_trigger_bp: integer(parsed.intraday_surge_trigger_bp, `${path}.intraday_surge_trigger_bp`),
    anchor_surge_trigger_bp: integer(parsed.anchor_surge_trigger_bp, `${path}.anchor_surge_trigger_bp`),
    hysteresis_exit_bp: integer(parsed.hysteresis_exit_bp, `${path}.hysteresis_exit_bp`, 1),
    max_daily_budget_bp: integer(parsed.max_daily_budget_bp, `${path}.max_daily_budget_bp`, 1),
    protect_cost_on_sell: boolean(parsed.protect_cost_on_sell, `${path}.protect_cost_on_sell`),
    ...("unlimited_cash" in parsed && parsed.unlimited_cash !== undefined ? { unlimited_cash: boolean(parsed.unlimited_cash, `${path}.unlimited_cash`) } : {}),
  }
}

export function parseSetup(value: unknown, path: string): SessionSetup {
  const parsed = record(value, path)
  exact(parsed, ["stocks", "npcs", "config", "strategy_params", "ticks_per_day", "auction_ticks", "closing_auction_ticks", "history_len", "t1_enabled", "float_allocation", "start_date", "simulation_policy_id", "runtime_sync_policy", ...("company_operations" in parsed ? ["company_operations"] : []), ...("groups" in parsed ? ["groups"] : []), ...("etf_market" in parsed ? ["etf_market"] : []), ...("stabilization_fund" in parsed ? ["stabilization_fund"] : []), ...SETUP_COMPANY_OPTION_KEYS.filter((key) => key in parsed)], path)
  const npcs = record(parsed.npcs, `${path}.npcs`)
  exact(npcs, ["retail_count", "inst_count", "hot_count", "retail_cash_median"], `${path}.npcs`)
  const config = record(parsed.config, `${path}.config`)
  exact(config, ["commission_rate", "commission_min", "stamp_tax_rate", "default_limit", "st_limit", "price_cage_enabled", "lot_size", "starting_cash", ...("intraday_u_curve_enabled" in config ? ["intraday_u_curve_enabled"] : []), ...("strategy_mode" in config ? ["strategy_mode"] : []), ...("simple_passive_only" in config ? ["simple_passive_only"] : [])], `${path}.config`)
  const strategyMode = "strategy_mode" in config
    ? oneOf(config.strategy_mode, `${path}.config.strategy_mode`, ["real", "simple"] as const)
    : undefined
  const passiveOnly = "simple_passive_only" in config
    ? boolean(config.simple_passive_only, `${path}.config.simple_passive_only`)
    : undefined
  if (passiveOnly && strategyMode !== "simple") {
    throw new SaveSchemaError(`${path}.config.simple_passive_only`, "仅在 strategy_mode 为 simple 时可启用")
  }
  const params = record(parsed.strategy_params, `${path}.strategy_params`)
  exact(params, ["retail", "inst", "hot"], `${path}.strategy_params`)
  const retail = record(params.retail, `${path}.strategy_params.retail`)
  const inst = record(params.inst, `${path}.strategy_params.inst`)
  const hot = record(params.hot, `${path}.strategy_params.hot`)
  exact(retail, ["arrival_rate", "order_size_mean", "chase_prob"], `${path}.strategy_params.retail`)
  exact(inst, ["margin", "order_size"], `${path}.strategy_params.inst`)
  exact(hot, ["lookback", "trend_threshold", "order_size"], `${path}.strategy_params.hot`)
  return {
    ...parseSetupCompanyOptions(parsed, path),
    ...("company_operations" in parsed ? { company_operations: parsed.company_operations === null ? null : parseCompanyOperationsConfig(parsed.company_operations, `${path}.company_operations`) } : {}),
    ...("groups" in parsed ? { groups: parseGroups(parsed.groups, `${path}.groups`) } : {}),
    stocks: array(parsed.stocks, `${path}.stocks`).map((item, index) => stock(item, `${path}.stocks[${index}]`)),
    npcs: { retail_count: integer(npcs.retail_count, `${path}.npcs.retail_count`, 0), inst_count: integer(npcs.inst_count, `${path}.npcs.inst_count`, 0), hot_count: integer(npcs.hot_count, `${path}.npcs.hot_count`, 0), retail_cash_median: money(npcs.retail_cash_median, `${path}.npcs.retail_cash_median`) },
    config: { commission_rate: finite(config.commission_rate, `${path}.config.commission_rate`), commission_min: money(config.commission_min, `${path}.config.commission_min`), stamp_tax_rate: finite(config.stamp_tax_rate, `${path}.config.stamp_tax_rate`), default_limit: finite(config.default_limit, `${path}.config.default_limit`), st_limit: finite(config.st_limit, `${path}.config.st_limit`), price_cage_enabled: boolean(config.price_cage_enabled, `${path}.config.price_cage_enabled`), lot_size: integer(config.lot_size, `${path}.config.lot_size`, 1), starting_cash: money(config.starting_cash, `${path}.config.starting_cash`), ...(strategyMode === undefined ? {} : { strategy_mode: strategyMode }), ...(passiveOnly === undefined ? {} : { simple_passive_only: passiveOnly }), ...("intraday_u_curve_enabled" in config && config.intraday_u_curve_enabled !== undefined ? { intraday_u_curve_enabled: boolean(config.intraday_u_curve_enabled, `${path}.config.intraday_u_curve_enabled`) } : {}) },
    strategy_params: { retail: { arrival_rate: finite(retail.arrival_rate, `${path}.strategy_params.retail.arrival_rate`), order_size_mean: integer(retail.order_size_mean, `${path}.strategy_params.retail.order_size_mean`, 0), chase_prob: finite(retail.chase_prob, `${path}.strategy_params.retail.chase_prob`) }, inst: { margin: finite(inst.margin, `${path}.strategy_params.inst.margin`), order_size: integer(inst.order_size, `${path}.strategy_params.inst.order_size`, 1) }, hot: { lookback: integer(hot.lookback, `${path}.strategy_params.hot.lookback`, 2), trend_threshold: finite(hot.trend_threshold, `${path}.strategy_params.hot.trend_threshold`), order_size: integer(hot.order_size, `${path}.strategy_params.hot.order_size`, 1) } },
    ticks_per_day: integer(parsed.ticks_per_day, `${path}.ticks_per_day`, 1), auction_ticks: integer(parsed.auction_ticks, `${path}.auction_ticks`, 0), closing_auction_ticks: integer(parsed.closing_auction_ticks, `${path}.closing_auction_ticks`, 0), history_len: integer(parsed.history_len, `${path}.history_len`, 0), t1_enabled: boolean(parsed.t1_enabled, `${path}.t1_enabled`), float_allocation: floatAllocation(parsed.float_allocation, `${path}.float_allocation`), start_date: civilDate(parsed.start_date, `${path}.start_date`), simulation_policy_id: string(parsed.simulation_policy_id, `${path}.simulation_policy_id`), runtime_sync_policy: oneOf(parsed.runtime_sync_policy, `${path}.runtime_sync_policy`, RUNTIME_SYNC_POLICIES),
    ...("etf_market" in parsed && parsed.etf_market !== undefined ? { etf_market: parseEtfMarketConfig(parsed.etf_market, `${path}.etf_market`) } : {}),
    ...("stabilization_fund" in parsed && parsed.stabilization_fund !== undefined ? { stabilization_fund: parseStabilizationFundConfig(parsed.stabilization_fund, `${path}.stabilization_fund`) } : {}),
  }
}

export function parseDailyCandle(value: unknown, path: string): DailyCandle {
  const parsed = record(value, path)
  const time = integer(parsed.time, `${path}.time`)
  try {
    candleDate(time)
  } catch (error) {
    throw new Error(`存档 ${path}.time 日期无效：${error instanceof Error ? error.message : String(error)}`)
  }
  const keys = "trade_stats" in parsed ? ["time", "open", "high", "low", "close", "volume", "trade_stats"] : ["time", "open", "high", "low", "close", "volume"]
  exact(parsed, keys, path)
  const stats = parsed.trade_stats === undefined ? undefined : nullable(parsed.trade_stats, `${path}.trade_stats`, (nested, statsPath) => {
    const result = record(nested, statsPath)
    exact(result, ["turnover_cents", "trade_count"], statsPath)
    return { turnover_cents: decimal(result.turnover_cents, `${statsPath}.turnover_cents`), trade_count: integer(result.trade_count, `${statsPath}.trade_count`, 0) }
  })
  return stats === undefined ? { time: integer(parsed.time, `${path}.time`), open: money(parsed.open, `${path}.open`), high: money(parsed.high, `${path}.high`), low: money(parsed.low, `${path}.low`), close: money(parsed.close, `${path}.close`), volume: integer(parsed.volume, `${path}.volume`, 0) } : { time: integer(parsed.time, `${path}.time`), open: money(parsed.open, `${path}.open`), high: money(parsed.high, `${path}.high`), low: money(parsed.low, `${path}.low`), close: money(parsed.close, `${path}.close`), volume: integer(parsed.volume, `${path}.volume`, 0), trade_stats: stats }
}

/** 运行快照 wire 形态：股票 map 键为数值 StockId 的 JSON 字符串形态（ADR 0041）。 */
export type WireRuntimeSnapshot = {
  readonly seq: number
  readonly tick: number
  readonly day: number
  readonly phase: string
  readonly markets: Record<string, MarketSnap>
  readonly accounts: Record<string, { readonly cash: string; readonly positions: Record<string, { readonly qty: number; readonly t1_locked: number; readonly invested_cents: string; readonly recovered_cents: string }>; readonly reserved_cash: string; readonly reserved_sell_qty: Record<string, number> }>
  readonly daily_candles: Record<string, readonly DailyCandle[]>
  readonly active_daily_candles: Record<string, DailyCandle>
  readonly etf_market?: unknown
  readonly stabilization_fund?: unknown
  readonly day_timing?: unknown
}

export function parseSnapshot(value: unknown, path: string): WireRuntimeSnapshot {
  const parsed = record(value, path)
  exact(parsed, ["seq", "tick", "day", "phase", "markets", "accounts", "daily_candles", "active_daily_candles", ...("etf_market" in parsed ? ["etf_market"] : []), ...("stabilization_fund" in parsed ? ["stabilization_fund"] : []), ...("day_timing" in parsed ? ["day_timing"] : [])], path)
  return { seq: integer(parsed.seq, `${path}.seq`, 0), tick: integer(parsed.tick, `${path}.tick`, 0), day: integer(parsed.day, `${path}.day`, 0), phase: oneOf(parsed.phase, `${path}.phase`, phase), markets: map(parsed.markets, `${path}.markets`, stockIdKey, (item, itemPath) => { const market = record(item, itemPath); exact(market, ["last_price", "last_close", "best_bid", "best_ask", "bids", "asks"], itemPath); return { last_price: money(market.last_price, `${itemPath}.last_price`), last_close: money(market.last_close, `${itemPath}.last_close`), best_bid: nullable(market.best_bid, `${itemPath}.best_bid`, money), best_ask: nullable(market.best_ask, `${itemPath}.best_ask`, money), bids: array(market.bids, `${itemPath}.bids`).map((quote, index) => { const tuple = array(quote, `${itemPath}.bids[${index}]`); if (tuple.length !== 2) throw new Error(`存档 ${itemPath}.bids[${index}] 必须是二元组`); return [money(tuple[0], `${itemPath}.bids[${index}][0]`), integer(tuple[1], `${itemPath}.bids[${index}][1]`, 0)] }), asks: array(market.asks, `${itemPath}.asks`).map((quote, index) => { const tuple = array(quote, `${itemPath}.asks[${index}]`); if (tuple.length !== 2) throw new Error(`存档 ${itemPath}.asks[${index}] 必须是二元组`); return [money(tuple[0], `${itemPath}.asks[${index}][0]`), integer(tuple[1], `${itemPath}.asks[${index}][1]`, 0)] }) } }), accounts: map(parsed.accounts, `${path}.accounts`, safeIntegerKey, (item, itemPath) => { const account = record(item, itemPath); exact(account, ["cash", "positions", "reserved_cash", "reserved_sell_qty"], itemPath); return { cash: money(account.cash, `${itemPath}.cash`), positions: map(account.positions, `${path}.positions`, stockIdKey, (position, positionPath) => { const result = record(position, positionPath); exact(result, ["qty", "t1_locked", "invested_cents", "recovered_cents"], positionPath); return { qty: integer(result.qty, `${positionPath}.qty`, 0), t1_locked: integer(result.t1_locked, `${positionPath}.t1_locked`, 0), invested_cents: money(result.invested_cents, `${positionPath}.invested_cents`), recovered_cents: money(result.recovered_cents, `${positionPath}.recovered_cents`) } }), reserved_cash: money(account.reserved_cash, `${itemPath}.reserved_cash`), reserved_sell_qty: map(account.reserved_sell_qty, `${itemPath}.reserved_sell_qty`, stockIdKey, (qty, qtyPath) => integer(qty, qtyPath, 0)) } }), daily_candles: map(parsed.daily_candles, `${path}.daily_candles`, stockIdKey, (items, itemPath) => array(items, itemPath).map((item, index) => parseDailyCandle(item, `${itemPath}[${index}]`))), active_daily_candles: map(parsed.active_daily_candles, `${path}.active_daily_candles`, stockIdKey, parseDailyCandle), ...("etf_market" in parsed && parsed.etf_market !== undefined ? { etf_market: parsed.etf_market } : {}), ...("stabilization_fund" in parsed && parsed.stabilization_fund !== undefined ? { stabilization_fund: parsed.stabilization_fund } : {}), ...("day_timing" in parsed && parsed.day_timing !== undefined ? { day_timing: parsed.day_timing } : {}) }
}
