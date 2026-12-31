import { SaveSchemaError, array, boolean, civilDate, exact, integer, map, nullable, record } from "../primitives.ts"
import { accountKey, marketMinute, money, stockKey, type StringMap } from "./common.ts"

export type CivilInstant = { readonly date: string; readonly second_of_day: number }
export type ExperienceMoment = { readonly civil_date: string; readonly market_minute: string; readonly trading_day: string }
export type ExperienceFeedback = {
  readonly latest_moment: ExperienceMoment | null
  readonly failure_events: readonly FailureEventRecord[]
  readonly stocks: StringMap<HoldingEpoch>
  readonly exit_records: readonly ExitRecord[]
}
export type FailureEventRecord = { readonly code: number; readonly order_id: string | null; readonly moment: ExperienceMoment }
export type HoldingEpoch = { readonly entry_moment: ExperienceMoment; readonly last_own_observation: OwnObservation | null; readonly institutional_fees_paid: string | null }
export type OwnObservation = { readonly price: string; readonly moment: ExperienceMoment }
export type ExitRecord = { readonly code: number; readonly order_id: string | null; readonly cooldown_until_market_minute: string | null; readonly realized_profit: boolean; readonly moment: ExperienceMoment }
export type RetailExperienceState = {
  readonly reference_equity: string | null
  readonly peak_equity: string | null
  readonly consecutive_failed_buys: number
  readonly stocks: StringMap<RetailStockExperience>
  readonly feedback?: ExperienceFeedback
}
export type RetailStockExperience = {
  readonly average_buy_nano_cents?: string
  readonly entry_reference_price: string | null
  readonly peak_price_since_entry: string | null
  readonly last_buy_price: string | null
  readonly adverse_move_recorded: boolean
  readonly last_buy_order_id: string | null
  readonly last_sell_order_id: string | null
  readonly last_trade_market_minute: string
  readonly last_observed_market_minute: string
  readonly cooldown_until_market_minute: string | null
}

export function parseCivilInstant(value: unknown, path: string): CivilInstant {
  const parsed = record(value, path)
  exact(parsed, ["date", "second_of_day"], path)
  const second_of_day = integer(parsed.second_of_day, `${path}.second_of_day`, 0)
  if (second_of_day >= 86_400) throw new Error(`存档 ${path}.second_of_day 必须小于 86400`)
  return { date: parseCivilDate(parsed.date, `${path}.date`), second_of_day }
}

export function parseRetailExperienceStates(value: unknown, path = "retail_experience"): StringMap<RetailExperienceState> {
  return map(value, path, accountKey, parseRetailExperienceState)
}

export function parseRetailExperienceState(value: unknown, path: string): RetailExperienceState {
  const parsed = record(value, path)
  const hasFeedback = "feedback" in parsed
  exact(parsed, hasFeedback ? ["reference_equity", "peak_equity", "consecutive_failed_buys", "stocks", "feedback"] : ["reference_equity", "peak_equity", "consecutive_failed_buys", "stocks"], path)
  return {
    reference_equity: nullable(parsed.reference_equity, `${path}.reference_equity`, money),
    peak_equity: nullable(parsed.peak_equity, `${path}.peak_equity`, money),
    consecutive_failed_buys: integer(parsed.consecutive_failed_buys, `${path}.consecutive_failed_buys`, 0),
    stocks: map(parsed.stocks, `${path}.stocks`, stockKey, parseRetailStockExperience),
    ...(hasFeedback ? { feedback: parseExperienceFeedback(parsed.feedback, `${path}.feedback`) } : {}),
  }
}

export function parseExperienceFeedback(value: unknown, path: string): ExperienceFeedback {
  const parsed = record(value, path)
  exact(parsed, ["latest_moment", "failure_events", "stocks", "exit_records"], path)
  return {
    latest_moment: nullable(parsed.latest_moment, `${path}.latest_moment`, parseExperienceMoment),
    failure_events: array(parsed.failure_events, `${path}.failure_events`).map((entry, index) => parseFailureEvent(entry, `${path}.failure_events[${index}]`)),
    stocks: map(parsed.stocks, `${path}.stocks`, stockKey, parseHoldingEpoch),
    exit_records: array(parsed.exit_records, `${path}.exit_records`).map((entry, index) => parseExitRecord(entry, `${path}.exit_records[${index}]`)),
  }
}

function parseRetailStockExperience(value: unknown, path: string): RetailStockExperience {
  const parsed = record(value, path)
  const key = "average_buy_nano_cents"
  const hasAverage = Object.hasOwn(parsed, key)
  exact(parsed, [...(hasAverage ? [key] : []), "entry_reference_price", "peak_price_since_entry", "last_buy_price", "adverse_move_recorded", "last_buy_order_id", "last_sell_order_id", "last_trade_market_minute", "last_observed_market_minute", "cooldown_until_market_minute"], path)
  const average = parsed[key]
  if (hasAverage && (typeof average !== "string" || !/^[1-9][0-9]{0,27}$/.test(average)
    || BigInt(average) <= 500000000n || BigInt(average) > 9223372036854775807000000000n)) {
    throw new SaveSchemaError(`${path}.${key}`, "个人买入均价必须是可落到正分的规范十进制字符串")
  }
  return { ...(hasAverage ? { average_buy_nano_cents: average as string } : {}), entry_reference_price: nullable(parsed.entry_reference_price, `${path}.entry_reference_price`, money), peak_price_since_entry: nullable(parsed.peak_price_since_entry, `${path}.peak_price_since_entry`, money), last_buy_price: nullable(parsed.last_buy_price, `${path}.last_buy_price`, money), adverse_move_recorded: boolean(parsed.adverse_move_recorded, `${path}.adverse_move_recorded`), last_buy_order_id: nullable(parsed.last_buy_order_id, `${path}.last_buy_order_id`, marketMinute), last_sell_order_id: nullable(parsed.last_sell_order_id, `${path}.last_sell_order_id`, marketMinute), last_trade_market_minute: marketMinute(parsed.last_trade_market_minute, `${path}.last_trade_market_minute`), last_observed_market_minute: marketMinute(parsed.last_observed_market_minute, `${path}.last_observed_market_minute`), cooldown_until_market_minute: nullable(parsed.cooldown_until_market_minute, `${path}.cooldown_until_market_minute`, marketMinute) }
}

function parseExperienceMoment(value: unknown, path: string): ExperienceMoment {
  const parsed = record(value, path)
  exact(parsed, ["civil_date", "market_minute", "trading_day"], path)
  return { civil_date: parseCivilDate(parsed.civil_date, `${path}.civil_date`), market_minute: marketMinute(parsed.market_minute, `${path}.market_minute`), trading_day: marketMinute(parsed.trading_day, `${path}.trading_day`) }
}

function parseFailureEvent(value: unknown, path: string): FailureEventRecord {
  const parsed = record(value, path)
  exact(parsed, ["code", "order_id", "moment"], path)
  return { code: parseStock(parsed.code, `${path}.code`), order_id: nullable(parsed.order_id, `${path}.order_id`, marketMinute), moment: parseExperienceMoment(parsed.moment, `${path}.moment`) }
}

function parseHoldingEpoch(value: unknown, path: string): HoldingEpoch {
  const parsed = record(value, path)
  exact(parsed, ["entry_moment", "last_own_observation", "institutional_fees_paid"], path)
  return { entry_moment: parseExperienceMoment(parsed.entry_moment, `${path}.entry_moment`), last_own_observation: nullable(parsed.last_own_observation, `${path}.last_own_observation`, parseOwnObservation), institutional_fees_paid: nullable(parsed.institutional_fees_paid, `${path}.institutional_fees_paid`, (nested, nestedPath) => { const result = money(nested, nestedPath); if (BigInt(result) < 0n) throw new Error(`存档 ${nestedPath} 费用不得为负`); return result }) }
}

function parseOwnObservation(value: unknown, path: string): OwnObservation {
  const parsed = record(value, path)
  exact(parsed, ["price", "moment"], path)
  return { price: money(parsed.price, `${path}.price`), moment: parseExperienceMoment(parsed.moment, `${path}.moment`) }
}

function parseExitRecord(value: unknown, path: string): ExitRecord {
  const parsed = record(value, path)
  exact(parsed, ["code", "order_id", "cooldown_until_market_minute", "realized_profit", "moment"], path)
  return { code: parseStock(parsed.code, `${path}.code`), order_id: nullable(parsed.order_id, `${path}.order_id`, marketMinute), cooldown_until_market_minute: nullable(parsed.cooldown_until_market_minute, `${path}.cooldown_until_market_minute`, marketMinute), realized_profit: boolean(parsed.realized_profit, `${path}.realized_profit`), moment: parseExperienceMoment(parsed.moment, `${path}.moment`) }
}

/** 存档 wire 的股票身份：数值 StockId（ADR 0041）。 */
function parseStock(value: unknown, path: string): number {
  const parsed = integer(value, path, 0)
  if (parsed > 4_294_967_295) throw new Error(`存档 ${path} 超出 u32 范围`)
  return parsed
}

function parseCivilDate(value: unknown, path: string): string {
  const date = civilDate(value, path)
  // civilDate 已验证月日和闰年；此处只补本领域的年份窗口。
  const year = Number(date.slice(0, 4))
  if (year < 1900 || year > 2199) throw new Error(`存档 ${path} 必须在公历验证窗口内`)
  return date
}
