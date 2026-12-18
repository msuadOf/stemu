import type { CatalogResolver } from "../catalog-resolver.ts";
import type { AuctionPoint } from "../../types/generated/AuctionPoint.ts";
import type { ContinuousPoint } from "../../types/generated/ContinuousPoint.ts";
import type { EntityTag } from "../../types/generated/EntityTag.ts";
import type { DayTickTiming } from "../../types/generated/DayTickTiming.ts";
import type { SnapshotDayTiming } from "../../types/generated/SnapshotDayTiming.ts";
import type { EtfMarketView } from "../../types/generated/EtfMarketView.ts";
import type { EventStableKey } from "../../types/generated/EventStableKey.ts";
import type { StabilizationFundView } from "../../types/generated/StabilizationFundView.ts";
import { boolean, exact, enumValue, field, mapEntries, normalizeSerdeValue, nullable, record, safeInteger, safeU8, safeU32, signedSafeInteger, singleOwnKey, text, values } from "./guards.ts";
import { decodeTickTimeseriesPayload } from "./binary.ts";
import { ProtocolError } from "./types.ts";
import {
  type CodedSnapshot,
  translateSnapshot,
  type WireAccountSnap,
  type WireCivilRefresh,
  type WireCivilUpdate,
  type WireEngineUpdate,
  type WireEvent,
  type WireEventFact,
  type WireSnapshot,
  type WireTickFrame,
  type WireTickTimeseriesPayload,
} from "./stock-identity.ts";
import { parseRuntimeDelta, parseRuntimeMirrorOrigin } from "./runtime-delta.ts";
import {
  parseDayStatus,
  parseDailyCandle,
  parseDecimalId,
  parseDepth,
  parseDisclosureKind,
  parseInstant,
  parseIsoDate,
  parseMarket,
  parseMoney,
  parseStock,
  TRADING_PHASES,
} from "./wire-values.ts";

const EVENT_NAMES = [
  "Trade", "AuctionTick", "AuctionCompleted", "PriceTick", "DayBoundary", "CivilDateAdvanced",
  "CompanyDisclosurePublished", "IntentRejected", "SettlementError", "OrderCanceled", "OrderAccepted",
] as const;
const EVENT_SOURCES = ["Sealed", "QuoteExpiry", "PriceTick", "DayEnd", "Session"] as const;
const REJECTION_REASONS = [
  "InsufficientCash", "InsufficientShares", "LimitExceeded", "PriceCageExceeded", "UnknownStock",
  "ExchangeClosed", "AuctionLimitOrderRequired", "AuctionOrderNotCancelable", "AuctionOrderEntryClosed", "InvalidQuantity",
  "OrderNotFound", "OrderAlreadyFilled", "NotOrderOwner",
] as const;
const CIVIL_KINDS = ["AfterClose", "BeforeOpen", "CivilAdvance"] as const;

function malformed(path: string, message: string): never {
  throw new ProtocolError("PROTOCOL_MALFORMED", path, message);
}

function entity(value: unknown, path: string): EntityTag {
  if (value === "Session") return "Session";
  const source = record(value, path);
  const kind = singleOwnKey(source, path, "实体必须是单一外部标签");
  const payload = source[kind];
  switch (kind) {
    case "Stock":
      // wire 股票身份为数值 StockId（u32）；翻译回代码串发生在 validate 之后的
      // stock-identity.ts，保证稳定键仍按数值比对。
      return { Stock: safeU32(payload, `${path}.Stock`) };
    case "Account":
      return { Account: parseDecimalId(payload, `${path}.Account`) };
    default:
      return malformed(path, `未知实体标签：${kind}`);
  }
}

function stableKey(value: unknown, path: string): EventStableKey {
  const source = record(value, path);
  exact(source, ["phase_rank", "entity", "source", "local_event_index"], path);
  return {
    phase_rank: safeU8(field(source, "phase_rank", path), `${path}.phase_rank`),
    entity: entity(field(source, "entity", path), `${path}.entity`),
    source: enumValue(field(source, "source", path), EVENT_SOURCES, `${path}.source`),
    local_event_index: safeInteger(field(source, "local_event_index", path), `${path}.local_event_index`),
  };
}

function openingOrder(value: unknown, path: string) {
  const order = record(value, path);
  exact(order, ["account", "side", "limit", "qty", "filled", "category", "motive"], path);
  return {
    account: nullable(order.account, parseDecimalId, `${path}.account`),
    side: enumValue(order.side, ["Buy", "Sell"] as const, `${path}.side`),
    limit: parseMoney(order.limit, `${path}.limit`),
    qty: safeU32(order.qty, `${path}.qty`),
    filled: safeU32(order.filled, `${path}.filled`),
    category: text(order.category, `${path}.category`),
    motive: text(order.motive, `${path}.motive`),
  };
}

function openingBook(value: unknown, path: string) {
  const book = record(value, path);
  const hasOrders = Object.hasOwn(book, "orders");
  exact(book, [...(hasOrders ? ["orders"] : []), "reference", "buy_at_reference", "sell_at_reference", "buy_at_open", "sell_at_open", "largest_buy_at_open", "largest_sell_at_open"], path);
  const shares = (key: string) => safeInteger(book[key], path + "." + key);
  return {
    ...(hasOrders ? { orders: values(book.orders, `${path}.orders`).map((entry, index) =>
      openingOrder(entry, `${path}.orders[${index}]`)) } : {}),
    reference: parseMoney(book.reference, path + ".reference"),
    buy_at_reference: shares("buy_at_reference"), sell_at_reference: shares("sell_at_reference"),
    buy_at_open: shares("buy_at_open"), sell_at_open: shares("sell_at_open"),
    largest_buy_at_open: shares("largest_buy_at_open"), largest_sell_at_open: shares("largest_sell_at_open"),
  };
}

function event(value: unknown, path: string): WireEvent {
  const source = record(value, path);
  const kind = singleOwnKey(source, path, "事件必须是一个已知外部标签变体");
  if (!isEventName(kind)) {
    malformed(path, "事件必须是一个已知外部标签变体");
  }
  const raw = source[kind];
  const payload = record(raw, `${path}.${kind}`);
  const seq = safeInteger(field(payload, "seq", `${path}.${kind}`), `${path}.${kind}.seq`);
  switch (kind) {
    case "Trade":
      exact(payload, ["seq", "code", "price", "qty", "maker", "taker"], `${path}.Trade`);
      return { Trade: { seq, code: safeU32(field(payload, "code", `${path}.Trade`), `${path}.Trade.code`), price: parseMoney(field(payload, "price", `${path}.Trade`), `${path}.Trade.price`), qty: safeU32(field(payload, "qty", `${path}.Trade`), `${path}.Trade.qty`), maker: parseDecimalId(field(payload, "maker", `${path}.Trade`), `${path}.Trade.maker`), taker: parseDecimalId(field(payload, "taker", `${path}.Trade`), `${path}.Trade.taker`) } };
    case "AuctionTick":
      exact(payload, ["seq", "tick", "phase", "code", "indicative_price", "matched_volume", "imbalance"], `${path}.AuctionTick`);
      return { AuctionTick: { seq, tick: safeInteger(field(payload, "tick", `${path}.AuctionTick`), `${path}.AuctionTick.tick`), phase: enumValue(field(payload, "phase", `${path}.AuctionTick`), TRADING_PHASES, `${path}.AuctionTick.phase`), code: safeU32(field(payload, "code", `${path}.AuctionTick`), `${path}.AuctionTick.code`), indicative_price: nullable(field(payload, "indicative_price", `${path}.AuctionTick`), parseMoney, `${path}.AuctionTick.indicative_price`), matched_volume: safeInteger(field(payload, "matched_volume", `${path}.AuctionTick`), `${path}.AuctionTick.matched_volume`), imbalance: safeInteger(field(payload, "imbalance", `${path}.AuctionTick`), `${path}.AuctionTick.imbalance`) } };
    case "AuctionCompleted": {
      const hasBook = Object.hasOwn(payload, "opening_book");
      exact(payload, ["seq", "tick", "phase", "code", "clearing_price", "matched_volume", ...(hasBook ? ["opening_book"] : [])], `${path}.AuctionCompleted`);
      return { AuctionCompleted: { ...(hasBook ? { opening_book: openingBook(payload.opening_book, path + ".AuctionCompleted.opening_book") } : {}), seq, tick: safeInteger(field(payload, "tick", `${path}.AuctionCompleted`), `${path}.AuctionCompleted.tick`), phase: enumValue(field(payload, "phase", `${path}.AuctionCompleted`), TRADING_PHASES, `${path}.AuctionCompleted.phase`), code: safeU32(field(payload, "code", `${path}.AuctionCompleted`), `${path}.AuctionCompleted.code`), clearing_price: nullable(field(payload, "clearing_price", `${path}.AuctionCompleted`), parseMoney, `${path}.AuctionCompleted.clearing_price`), matched_volume: safeInteger(field(payload, "matched_volume", `${path}.AuctionCompleted`), `${path}.AuctionCompleted.matched_volume`) } };
    }
    case "PriceTick":
      exact(payload, ["seq", "tick", "code", "last_price", "daily_candle", "bids", "asks"], `${path}.PriceTick`);
      return { PriceTick: { seq, tick: safeInteger(field(payload, "tick", `${path}.PriceTick`), `${path}.PriceTick.tick`), code: safeU32(field(payload, "code", `${path}.PriceTick`), `${path}.PriceTick.code`), last_price: parseMoney(field(payload, "last_price", `${path}.PriceTick`), `${path}.PriceTick.last_price`), daily_candle: parseDailyCandle(field(payload, "daily_candle", `${path}.PriceTick`), `${path}.PriceTick.daily_candle`), bids: parseDepth(field(payload, "bids", `${path}.PriceTick`), `${path}.PriceTick.bids`), asks: parseDepth(field(payload, "asks", `${path}.PriceTick`), `${path}.PriceTick.asks`) } };
    case "DayBoundary":
      exact(payload, ["seq", "day", "closed_daily_candles"], `${path}.DayBoundary`);
      return { DayBoundary: { seq, day: safeU32(field(payload, "day", `${path}.DayBoundary`), `${path}.DayBoundary.day`), closed_daily_candles: mapEntries(field(payload, "closed_daily_candles", `${path}.DayBoundary`), `${path}.DayBoundary.closed_daily_candles`, parseDailyCandle) } };
    case "CivilDateAdvanced":
      exact(payload, ["seq", "settled_date", "next_date", "next_status"], `${path}.CivilDateAdvanced`);
      return { CivilDateAdvanced: { seq, settled_date: parseIsoDate(field(payload, "settled_date", `${path}.CivilDateAdvanced`), `${path}.CivilDateAdvanced.settled_date`), next_date: parseIsoDate(field(payload, "next_date", `${path}.CivilDateAdvanced`), `${path}.CivilDateAdvanced.next_date`), next_status: parseDayStatus(field(payload, "next_status", `${path}.CivilDateAdvanced`), `${path}.CivilDateAdvanced.next_status`) } };
    case "CompanyDisclosurePublished":
      exact(payload, ["seq", "publication_id", "company", "published_at", "kind"], `${path}.CompanyDisclosurePublished`);
      return { CompanyDisclosurePublished: { seq, publication_id: safeU32(field(payload, "publication_id", `${path}.CompanyDisclosurePublished`), `${path}.CompanyDisclosurePublished.publication_id`), company: safeU32(field(payload, "company", `${path}.CompanyDisclosurePublished`), `${path}.CompanyDisclosurePublished.company`), published_at: parseInstant(field(payload, "published_at", `${path}.CompanyDisclosurePublished`), `${path}.CompanyDisclosurePublished.published_at`), kind: parseDisclosureKind(field(payload, "kind", `${path}.CompanyDisclosurePublished`), `${path}.CompanyDisclosurePublished.kind`) } };
    case "IntentRejected":
      exact(payload, ["seq", "account", "code", "reason"], `${path}.IntentRejected`);
      return { IntentRejected: { seq, account: parseDecimalId(field(payload, "account", `${path}.IntentRejected`), `${path}.IntentRejected.account`), code: safeU32(field(payload, "code", `${path}.IntentRejected`), `${path}.IntentRejected.code`), reason: enumValue(field(payload, "reason", `${path}.IntentRejected`), REJECTION_REASONS, `${path}.IntentRejected.reason`) } };
    case "SettlementError":
      exact(payload, ["seq", "account", "code", "reason"], `${path}.SettlementError`);
      return { SettlementError: { seq, account: parseDecimalId(field(payload, "account", `${path}.SettlementError`), `${path}.SettlementError.account`), code: safeU32(field(payload, "code", `${path}.SettlementError`), `${path}.SettlementError.code`), reason: text(field(payload, "reason", `${path}.SettlementError`), `${path}.SettlementError.reason`) } };
    case "OrderCanceled":
      exact(payload, ["seq", "account", "code", "id", "remaining_qty"], `${path}.OrderCanceled`);
      return { OrderCanceled: { seq, account: parseDecimalId(field(payload, "account", `${path}.OrderCanceled`), `${path}.OrderCanceled.account`), code: safeU32(field(payload, "code", `${path}.OrderCanceled`), `${path}.OrderCanceled.code`), id: safeInteger(field(payload, "id", `${path}.OrderCanceled`), `${path}.OrderCanceled.id`), remaining_qty: safeU32(field(payload, "remaining_qty", `${path}.OrderCanceled`), `${path}.OrderCanceled.remaining_qty`) } };
    case "OrderAccepted":
      exact(payload, ["seq", "account", "code", "id", "side", "price", "remaining_qty"], `${path}.OrderAccepted`);
      return { OrderAccepted: { seq, account: parseDecimalId(field(payload, "account", `${path}.OrderAccepted`), `${path}.OrderAccepted.account`), code: safeU32(field(payload, "code", `${path}.OrderAccepted`), `${path}.OrderAccepted.code`), id: safeInteger(field(payload, "id", `${path}.OrderAccepted`), `${path}.OrderAccepted.id`), side: enumValue(field(payload, "side", `${path}.OrderAccepted`), ["Buy", "Sell"], `${path}.OrderAccepted.side`), price: parseMoney(field(payload, "price", `${path}.OrderAccepted`), `${path}.OrderAccepted.price`), remaining_qty: safeU32(field(payload, "remaining_qty", `${path}.OrderAccepted`), `${path}.OrderAccepted.remaining_qty`) } };
    default:
      return malformed(path, `未处理事件变体：${kind}`);
  }
}

function isEventName(value: string | undefined): value is typeof EVENT_NAMES[number] {
  return value !== undefined && EVENT_NAMES.some((candidate) => candidate === value);
}

function fact(value: unknown, path: string): WireEventFact {
  const source = record(value, path);
  exact(source, ["key", "event"], path);
  return { key: stableKey(field(source, "key", path), `${path}.key`), event: event(field(source, "event", path), `${path}.event`) };
}

function continuous(value: unknown, path: string): ContinuousPoint {
  const source = record(value, path);
  const hasIopv = Object.hasOwn(source, "iopv");
  const hasEtfShares = Object.hasOwn(source, "etf_issued_shares");
  const allowedKeys = [
    "tick",
    "phase",
    "last_price",
    "cumulative_volume",
    "bids",
    "asks",
    ...(hasIopv ? ["iopv"] : []),
    ...(hasEtfShares ? ["etf_issued_shares"] : []),
  ];
  exact(source, allowedKeys, path);
  const parsed: ContinuousPoint = {
    tick: safeInteger(field(source, "tick", path), `${path}.tick`),
    phase: enumValue(field(source, "phase", path), TRADING_PHASES, `${path}.phase`),
    last_price: parseMoney(field(source, "last_price", path), `${path}.last_price`),
    cumulative_volume: safeInteger(field(source, "cumulative_volume", path), `${path}.cumulative_volume`),
    bids: parseDepth(field(source, "bids", path), `${path}.bids`),
    asks: parseDepth(field(source, "asks", path), `${path}.asks`),
    ...(hasIopv && source.iopv !== undefined && source.iopv !== null
      ? { iopv: parseMoney(source.iopv, `${path}.iopv`) }
      : {}),
    ...(hasEtfShares && source.etf_issued_shares !== undefined && source.etf_issued_shares !== null
      ? { etf_issued_shares: safeInteger(source.etf_issued_shares, `${path}.etf_issued_shares`) }
      : {}),
  };
  return parsed;
}

function auction(value: unknown, path: string): AuctionPoint {
  const source = record(value, path);
  exact(source, ["key", "tick", "kind", "phase", "indicative_price", "matched_volume", "imbalance"], path);
  return { key: stableKey(field(source, "key", path), `${path}.key`), tick: safeInteger(field(source, "tick", path), `${path}.tick`), kind: enumValue(field(source, "kind", path), ["Indication", "Completion"], `${path}.kind`), phase: enumValue(field(source, "phase", path), TRADING_PHASES, `${path}.phase`), indicative_price: nullable(field(source, "indicative_price", path), parseMoney, `${path}.indicative_price`), matched_volume: safeInteger(field(source, "matched_volume", path), `${path}.matched_volume`), imbalance: nullable(field(source, "imbalance", path), safeInteger, `${path}.imbalance`) };
}

function payload(value: unknown, path: string): WireTickTimeseriesPayload {
  const source = record(value, path);
  exact(source, ["markets", "active_daily_candles", "closed_daily_candles", "auction_points", "continuous_points"], path);
  return {
    markets: mapEntries(field(source, "markets", path), `${path}.markets`, parseMarket),
    active_daily_candles: mapEntries(field(source, "active_daily_candles", path), `${path}.active_daily_candles`, parseDailyCandle),
    closed_daily_candles: mapEntries(field(source, "closed_daily_candles", path), `${path}.closed_daily_candles`, parseDailyCandle),
    auction_points: mapEntries(field(source, "auction_points", path), `${path}.auction_points`, (points, pointPath) => values(points, pointPath).map((point, index) => auction(point, `${pointPath}[${index}]`))),
    continuous_points: mapEntries(field(source, "continuous_points", path), `${path}.continuous_points`, continuous),
  };
}

const STABILIZATION_MODES = ["Idle", "Support", "CoolDown", "Rebalance"] as const;

function parseEtfMarketView(value: unknown, path: string): EtfMarketView {
  const source = record(value, path);
  const optionalKeys = [
    "issued_shares",
    "basket_unit_shares",
    "total_created_baskets",
    "total_redeemed_baskets",
    "pcf",
  ].filter((key) => Object.hasOwn(source, key));
  exact(
    source,
    ["code", "iopv", "premium_bp", "market_maker_inventory", "hedging_enabled", ...optionalKeys],
    path,
  );
  const pcfRaw = Object.hasOwn(source, "pcf") ? source.pcf : undefined;
  let pcf: { code: string; shares_per_basket: number }[] | undefined;
  if (pcfRaw !== undefined && pcfRaw !== null) {
    if (!Array.isArray(pcfRaw)) {
      throw new ProtocolError("PROTOCOL_MALFORMED", `${path}.pcf`, `${path}.pcf 必须为数组`);
    }
    pcf = pcfRaw.map((item: unknown, idx: number) => {
      const entry = record(item, `${path}.pcf[${idx}]`);
      exact(entry, ["code", "shares_per_basket"], `${path}.pcf[${idx}]`);
      return {
        code: text(field(entry, "code", `${path}.pcf[${idx}]`), `${path}.pcf[${idx}].code`),
        shares_per_basket: safeInteger(
          field(entry, "shares_per_basket", `${path}.pcf[${idx}]`),
          `${path}.pcf[${idx}].shares_per_basket`,
        ),
      };
    });
  }
  return {
    code: text(field(source, "code", path), `${path}.code`),
    iopv: parseMoney(field(source, "iopv", path), `${path}.iopv`),
    premium_bp: signedSafeInteger(field(source, "premium_bp", path), `${path}.premium_bp`),
    market_maker_inventory: safeInteger(field(source, "market_maker_inventory", path), `${path}.market_maker_inventory`),
    hedging_enabled: boolean(field(source, "hedging_enabled", path), `${path}.hedging_enabled`),
    ...(Object.hasOwn(source, "issued_shares") && source.issued_shares !== undefined && source.issued_shares !== null
      ? { issued_shares: safeInteger(source.issued_shares, `${path}.issued_shares`) }
      : {}),
    ...(Object.hasOwn(source, "basket_unit_shares") && source.basket_unit_shares !== undefined && source.basket_unit_shares !== null
      ? { basket_unit_shares: safeInteger(source.basket_unit_shares, `${path}.basket_unit_shares`) }
      : {}),
    ...(Object.hasOwn(source, "total_created_baskets") && source.total_created_baskets !== undefined && source.total_created_baskets !== null
      ? { total_created_baskets: safeInteger(source.total_created_baskets, `${path}.total_created_baskets`) }
      : {}),
    ...(Object.hasOwn(source, "total_redeemed_baskets") && source.total_redeemed_baskets !== undefined && source.total_redeemed_baskets !== null
      ? { total_redeemed_baskets: safeInteger(source.total_redeemed_baskets, `${path}.total_redeemed_baskets`) }
      : {}),
    ...(pcf !== undefined ? { pcf } : {}),
  };
}

function parseStabilizationFundView(value: unknown, path: string): StabilizationFundView {
  const source = record(value, path);
  const hasAvgCost = Object.hasOwn(source, "avg_cost");
  exact(
    source,
    hasAvgCost
      ? [
          "target_code",
          "mode",
          "inventory_exhausted",
          "anchor_price",
          "cash",
          "shares",
          "sellable_shares",
          "avg_cost",
          "daily_buy_amount",
          "daily_sell_amount",
          "total_buy_amount",
          "total_sell_amount",
        ]
      : [
          "target_code",
          "mode",
          "inventory_exhausted",
          "anchor_price",
          "cash",
          "shares",
          "sellable_shares",
          "daily_buy_amount",
          "daily_sell_amount",
          "total_buy_amount",
          "total_sell_amount",
        ],
    path,
  );
  const avgCostRaw = hasAvgCost ? source.avg_cost : undefined;
  return {
    target_code: text(field(source, "target_code", path), `${path}.target_code`),
    mode: enumValue(field(source, "mode", path), STABILIZATION_MODES, `${path}.mode`),
    inventory_exhausted: boolean(field(source, "inventory_exhausted", path), `${path}.inventory_exhausted`),
    anchor_price: parseMoney(field(source, "anchor_price", path), `${path}.anchor_price`),
    cash: parseMoney(field(source, "cash", path), `${path}.cash`),
    shares: safeInteger(field(source, "shares", path), `${path}.shares`),
    sellable_shares: safeInteger(field(source, "sellable_shares", path), `${path}.sellable_shares`),
    ...(avgCostRaw !== undefined && avgCostRaw !== null
      ? { avg_cost: parseMoney(avgCostRaw, `${path}.avg_cost`) }
      : {}),
    daily_buy_amount: parseMoney(field(source, "daily_buy_amount", path), `${path}.daily_buy_amount`),
    daily_sell_amount: parseMoney(field(source, "daily_sell_amount", path), `${path}.daily_sell_amount`),
    total_buy_amount: parseMoney(field(source, "total_buy_amount", path), `${path}.total_buy_amount`),
    total_sell_amount: parseMoney(field(source, "total_sell_amount", path), `${path}.total_sell_amount`),
  };
}

/** 原始（数值 StockId 键）快照解析：仅供 parseEngineUpdate 组装原始 EngineUpdate 使用。 */
function parseDayTickTiming(value: unknown, path: string): DayTickTiming {
  const source = record(value, path);
  exact(source, ["ticks_per_day", "auction_ticks", "closing_auction_ticks"], path);
  return {
    ticks_per_day: safeInteger(field(source, "ticks_per_day", path), `${path}.ticks_per_day`, 1),
    auction_ticks: safeInteger(field(source, "auction_ticks", path), `${path}.auction_ticks`, 0),
    closing_auction_ticks: safeInteger(field(source, "closing_auction_ticks", path), `${path}.closing_auction_ticks`, 0),
  };
}

function parseSnapshotDayTiming(value: unknown, path: string): SnapshotDayTiming {
  const source = record(value, path);
  const allowed = [
    "day_start_tick",
    "ticks_per_day",
    "auction_ticks",
    "closing_auction_ticks",
    ...(Object.hasOwn(source, "pending_next_day") ? ["pending_next_day"] : []),
  ];
  exact(source, allowed, path);
  const pendingRaw = Object.hasOwn(source, "pending_next_day") ? source.pending_next_day : undefined;
  return {
    day_start_tick: safeInteger(field(source, "day_start_tick", path), `${path}.day_start_tick`, 0),
    ticks_per_day: safeInteger(field(source, "ticks_per_day", path), `${path}.ticks_per_day`, 1),
    auction_ticks: safeInteger(field(source, "auction_ticks", path), `${path}.auction_ticks`, 0),
    closing_auction_ticks: safeInteger(field(source, "closing_auction_ticks", path), `${path}.closing_auction_ticks`, 0),
    ...(pendingRaw !== undefined && pendingRaw !== null
      ? { pending_next_day: parseDayTickTiming(pendingRaw, `${path}.pending_next_day`) }
      : {}),
  };
}

export function parseSnapshotRaw(value: unknown, path = "Snapshot"): WireSnapshot {
  const source = record(normalizeSerdeValue(value, path), path);
  const allowedKeys = [
    "seq",
    "tick",
    "day",
    "phase",
    "mirror_origin",
    "markets",
    "accounts",
    "daily_candles",
    "active_daily_candles",
    ...(Object.hasOwn(source, "etf_market") ? ["etf_market"] : []),
    ...(Object.hasOwn(source, "stabilization_fund") ? ["stabilization_fund"] : []),
    ...(Object.hasOwn(source, "day_timing") ? ["day_timing"] : []),
  ];
  exact(source, allowedKeys, path);
  const etfRaw = Object.hasOwn(source, "etf_market") ? source.etf_market : undefined;
  const stabRaw = Object.hasOwn(source, "stabilization_fund") ? source.stabilization_fund : undefined;
  const dayTimingRaw = Object.hasOwn(source, "day_timing") ? source.day_timing : undefined;
  const snapshot: WireSnapshot = {
    seq: safeInteger(field(source, "seq", path), `${path}.seq`),
    tick: safeInteger(field(source, "tick", path), `${path}.tick`),
    day: safeU32(field(source, "day", path), `${path}.day`),
    phase: enumValue(field(source, "phase", path), TRADING_PHASES, `${path}.phase`),
    mirror_origin: parseRuntimeMirrorOrigin(field(source, "mirror_origin", path), `${path}.mirror_origin`),
    markets: mapEntries(field(source, "markets", path), `${path}.markets`, parseMarket),
    accounts: mapEntries(field(source, "accounts", path), `${path}.accounts`, account),
    daily_candles: mapEntries(field(source, "daily_candles", path), `${path}.daily_candles`, (candles, candlePath) => values(candles, candlePath).map((candle, index) => parseDailyCandle(candle, `${candlePath}[${index}]`))),
    active_daily_candles: mapEntries(field(source, "active_daily_candles", path), `${path}.active_daily_candles`, parseDailyCandle),
    ...(etfRaw !== undefined && etfRaw !== null ? { etf_market: parseEtfMarketView(etfRaw, `${path}.etf_market`) } : {}),
    ...(stabRaw !== undefined && stabRaw !== null ? { stabilization_fund: parseStabilizationFundView(stabRaw, `${path}.stabilization_fund`) } : {}),
    ...(dayTimingRaw !== undefined && dayTimingRaw !== null ? { day_timing: parseSnapshotDayTiming(dayTimingRaw, `${path}.day_timing`) } : {}),
  };
  if (snapshot.mirror_origin.source_tick > snapshot.tick) malformed(`${path}.mirror_origin.source_tick`, "来源 tick 不得晚于运行 tick");
  return snapshot;
}

/** 基线快照摄入：解析原始数值形态后立即翻译为代码串键（ADR 0041）。 */
export function parseProtocolSnapshot(value: unknown, path: string, identity: CatalogResolver): CodedSnapshot {
  const snapshot = translateSnapshot(parseSnapshotRaw(value, path), path, identity);
  for (const [accountId, account] of Object.entries(snapshot.accounts)) {
    for (const code of Object.keys(account.positions)) {
      if (!Object.hasOwn(snapshot.markets, code)) {
        malformed(`${path}.accounts.${accountId}.positions.${code}`, `持仓 ${code} 缺少行情，不能估值`);
      }
    }
  }
  return snapshot;
}

function account(value: unknown, path: string): WireAccountSnap {
  const source = record(value, path);
  exact(source, ["cash", "positions", "reserved_cash", "reserved_sell_qty"], path);
  return {
    cash: parseMoney(field(source, "cash", path), `${path}.cash`),
    positions: mapEntries(field(source, "positions", path), `${path}.positions`, (position, positionPath) => {
      const parsed = record(position, positionPath);
      exact(parsed, ["qty", "t1_locked", "invested_cents", "recovered_cents"], positionPath);
      return { qty: safeU32(field(parsed, "qty", positionPath), `${positionPath}.qty`), t1_locked: safeU32(field(parsed, "t1_locked", positionPath), `${positionPath}.t1_locked`), invested_cents: parseMoney(field(parsed, "invested_cents", positionPath), `${positionPath}.invested_cents`), recovered_cents: parseMoney(field(parsed, "recovered_cents", positionPath), `${positionPath}.recovered_cents`) };
    }),
    reserved_cash: parseMoney(field(source, "reserved_cash", path), `${path}.reserved_cash`),
    reserved_sell_qty: mapEntries(field(source, "reserved_sell_qty", path), `${path}.reserved_sell_qty`, safeU32),
  };
}

function frame(value: unknown, path: string): WireTickFrame {
  const source = record(value, path);
  exact(source, ["tick", "facts", "timeseries_payload", "seq_from", "seq_to"], path);
  const rawPayload = field(source, "timeseries_payload", path);
  const timeseriesPayload = rawPayload instanceof Uint8Array
    ? decodeTickTimeseriesPayload(rawPayload, `${path}.timeseries_payload`)
    : payload(rawPayload, `${path}.timeseries_payload`);
  return { tick: safeInteger(field(source, "tick", path), `${path}.tick`), facts: values(field(source, "facts", path), `${path}.facts`).map((entry, index) => fact(entry, `${path}.facts[${index}]`)), timeseries_payload: timeseriesPayload, seq_from: safeInteger(field(source, "seq_from", path), `${path}.seq_from`), seq_to: safeInteger(field(source, "seq_to", path), `${path}.seq_to`) };
}

/** 原始（数值 StockId 键）基线分时帧数组解析：供缺口重同步恢复当日竞价与分钟分时。 */
export function parseProtocolIntradayFramesRaw(value: unknown, path: string): readonly WireTickFrame[] {
  return values(normalizeSerdeValue(value, path), path).map((entry, index) => frame(entry, `${path}[${index}]`));
}

function refresh(value: unknown, path: string): WireCivilRefresh {
  const source = record(value, path);
  exact(source, ["ticks_per_day", "snapshot", "securities", "intraday", "public_publication_ids"], path);
  return { ticks_per_day: safeInteger(field(source, "ticks_per_day", path), `${path}.ticks_per_day`, 1), snapshot: parseSnapshotRaw(field(source, "snapshot", path), `${path}.snapshot`), securities: values(field(source, "securities", path), `${path}.securities`).map((entry, index) => parseStock(entry, `${path}.securities[${index}]`)), intraday: values(field(source, "intraday", path), `${path}.intraday`).map((entry, index) => frame(entry, `${path}.intraday[${index}]`)), public_publication_ids: values(field(source, "public_publication_ids", path), `${path}.public_publication_ids`).map((entry, index) => parseDecimalId(entry, `${path}.public_publication_ids[${index}]`)) };
}

function civil(value: unknown, path: string): WireCivilUpdate {
  const source = record(value, path);
  exact(source, ["boundary", "kinds", "tick", "civil_date", "facts", "seq_from", "seq_to", "refresh"], path);
  const boundary = record(field(source, "boundary", path), `${path}.boundary`);
  exact(boundary, ["settled_date", "settled_phase", "next_date", "next_status"], `${path}.boundary`);
  return {
    boundary: { settled_date: parseIsoDate(field(boundary, "settled_date", `${path}.boundary`), `${path}.boundary.settled_date`), settled_phase: enumValue(field(boundary, "settled_phase", `${path}.boundary`), ["IntradayTrading", "ClosedDay"], `${path}.boundary.settled_phase`), next_date: parseIsoDate(field(boundary, "next_date", `${path}.boundary`), `${path}.boundary.next_date`), next_status: parseDayStatus(field(boundary, "next_status", `${path}.boundary`), `${path}.boundary.next_status`) },
    kinds: values(field(source, "kinds", path), `${path}.kinds`).map((entry, index) => enumValue(entry, CIVIL_KINDS, `${path}.kinds[${index}]`)),
    tick: safeInteger(field(source, "tick", path), `${path}.tick`),
    civil_date: parseIsoDate(field(source, "civil_date", path), `${path}.civil_date`),
    facts: values(field(source, "facts", path), `${path}.facts`).map((entry, index) => fact(entry, `${path}.facts[${index}]`)),
    seq_from: safeInteger(field(source, "seq_from", path), `${path}.seq_from`),
    seq_to: safeInteger(field(source, "seq_to", path), `${path}.seq_to`),
    refresh: refresh(field(source, "refresh", path), `${path}.refresh`),
  };
}

export function parseEngineUpdate(value: unknown): WireEngineUpdate {
  const source = record(normalizeSerdeValue(value, "EngineUpdate"), "EngineUpdate");
  const entries = Object.entries(source);
  if (entries.length !== 1) malformed("EngineUpdate", "EngineUpdate 必须恰有一个外部标签");
  const [kind, payloadValue] = entries[0] ?? malformed("EngineUpdate", "EngineUpdate 标签缺失");
  switch (kind) {
    case "TickBatch": {
      const payload = record(payloadValue, "EngineUpdate.TickBatch");
      const hasDelta = Object.hasOwn(payload, "runtime_delta");
      exact(payload, hasDelta ? ["frames", "runtime_snapshot", "runtime_delta"] : ["frames", "runtime_snapshot"], "EngineUpdate.TickBatch");
      const batch = { frames: values(field(payload, "frames", "EngineUpdate.TickBatch"), "EngineUpdate.TickBatch.frames").map((entry, index) => frame(entry, `EngineUpdate.TickBatch.frames[${index}]`)), runtime_snapshot: nullable(field(payload, "runtime_snapshot", "EngineUpdate.TickBatch"), parseSnapshotRaw, "EngineUpdate.TickBatch.runtime_snapshot") };
      return { TickBatch: hasDelta ? { ...batch, runtime_delta: parseRuntimeDelta(field(payload, "runtime_delta", "EngineUpdate.TickBatch"), "EngineUpdate.TickBatch.runtime_delta", account) } : batch };
    }
    case "CivilSettlement":
      return { CivilUpdate: { ...civil(payloadValue, "EngineUpdate.CivilSettlement"), settlementOnly: true } };
    case "CivilUpdate":
      return { CivilUpdate: civil(payloadValue, "EngineUpdate.CivilUpdate") };
    default:
      return malformed("EngineUpdate", `未知 EngineUpdate 变体：${kind}`);
  }
}
