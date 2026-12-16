import { exact, field, record, values, safeU32 } from "./protocol/guards.ts";
import type { CatalogResolver } from "./catalog-resolver.ts";

export type MarketMonitorPhase = "InitialBaseline" | "DayEnd";
export type MarketMonitorAccountKind = "Player" | "Retail" | "Inst" | "Hot";

export interface MarketMonitorCategoryStats {
  readonly kind: MarketMonitorAccountKind;
  readonly account_count: number;
  readonly empty_accounts: number;
  readonly holding_accounts: number;
  readonly total_cash: string;
  readonly total_market_value: string;
  readonly total_shares: string;
}

export interface MarketMonitorPositionBucket {
  readonly label: string;
  readonly account_count: number;
}

export interface MarketMonitorStockStats {
  readonly code: string;
  readonly last_price: string;
  readonly float_shares: number;
  readonly holder_accounts: number;
  readonly player_shares: number;
  readonly retail_shares: number;
  readonly inst_shares: number;
  readonly hot_shares: number;
}

export interface MarketMonitorSnapshot {
  readonly civil_date: string;
  readonly trading_day: number;
  readonly phase: MarketMonitorPhase;
  readonly initial_total_cash: string | null;
  readonly current_total_cash: string;
  readonly current_total_market_value: string;
  readonly total_accounts: number;
  readonly empty_position_accounts: number;
  readonly holding_accounts: number;
  readonly categories: readonly MarketMonitorCategoryStats[];
  readonly position_buckets: readonly MarketMonitorPositionBucket[];
  readonly stocks: readonly MarketMonitorStockStats[];
}

function moneyString(value: unknown, path: string): string {
  if (typeof value !== "string" || !/^-?\d+$/.test(value)) {
    throw new Error(`${path} 必须是规范整数分字符串`);
  }
  return value;
}

function u64String(value: unknown, path: string): string {
  if (typeof value !== "string" || !/^\d+$/.test(value)) {
    throw new Error(`${path} 必须是非负整数字符串`);
  }
  return value;
}

function civilDateString(value: unknown, path: string): string {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(value)) {
    throw new Error(`${path} 必须是 YYYY-MM-DD 日期字符串`);
  }
  return value;
}

/** 严格解析并翻译引擎返回的每日市场监控快照（wire StockId 译为 6 位证券代码）。 */
export function parseMarketMonitor(value: unknown, identity: CatalogResolver): MarketMonitorSnapshot {
  const source = record(value, "市场监控响应");
  exact(
    source,
    [
      "civil_date",
      "trading_day",
      "phase",
      "initial_total_cash",
      "current_total_cash",
      "current_total_market_value",
      "total_accounts",
      "empty_position_accounts",
      "holding_accounts",
      "categories",
      "position_buckets",
      "stocks",
    ],
    "市场监控响应",
  );
  const phase = field(source, "phase", "市场监控响应");
  if (phase !== "InitialBaseline" && phase !== "DayEnd") {
    throw new Error(`市场监控响应.phase 非法：${String(phase)}`);
  }
  const initialCashRaw = field(source, "initial_total_cash", "市场监控响应");
  const initial_total_cash = initialCashRaw === null ? null : moneyString(initialCashRaw, "市场监控响应.initial_total_cash");
  const total_accounts = safeU32(source.total_accounts, "市场监控响应.total_accounts");
  const empty_position_accounts = safeU32(source.empty_position_accounts, "市场监控响应.empty_position_accounts");
  const holding_accounts = safeU32(source.holding_accounts, "市场监控响应.holding_accounts");
  if (empty_position_accounts + holding_accounts !== total_accounts) {
    throw new Error("市场监控响应的空仓与持仓账户数之和不等于总账户数");
  }

  const expectedKinds: readonly MarketMonitorAccountKind[] = ["Player", "Retail", "Inst", "Hot"];
  const categories = values(field(source, "categories", "市场监控响应"), "市场监控响应.categories").map((raw, idx) => {
    const path = `市场监控响应.categories[${idx}]`;
    const item = record(raw, path);
    exact(item, ["kind", "account_count", "empty_accounts", "holding_accounts", "total_cash", "total_market_value", "total_shares"], path);
    const kind = field(item, "kind", path);
    const expectedKind = expectedKinds[idx];
    if (kind !== expectedKind) {
      throw new Error(`${path}.kind 必须按 Player/Retail/Inst/Hot 完整排列`);
    }
    const account_count = safeU32(item.account_count, `${path}.account_count`);
    const empty_accounts = safeU32(item.empty_accounts, `${path}.empty_accounts`);
    const holding_accounts_cat = safeU32(item.holding_accounts, `${path}.holding_accounts`);
    if (empty_accounts + holding_accounts_cat !== account_count) {
      throw new Error(`${path} 空仓与持仓人数之和不等于类内账户数`);
    }
    return {
      kind: expectedKind,
      account_count,
      empty_accounts,
      holding_accounts: holding_accounts_cat,
      total_cash: moneyString(item.total_cash, `${path}.total_cash`),
      total_market_value: moneyString(item.total_market_value, `${path}.total_market_value`),
      total_shares: u64String(item.total_shares, `${path}.total_shares`),
    };
  });
  if (categories.length !== 4) {
    throw new Error("市场监控响应.categories 必须包含全部 4 类账户");
  }

  const position_buckets = values(field(source, "position_buckets", "市场监控响应"), "市场监控响应.position_buckets").map((raw, idx) => {
    const path = `市场监控响应.position_buckets[${idx}]`;
    const item = record(raw, path);
    exact(item, ["label", "account_count"], path);
    const label = field(item, "label", path);
    if (typeof label !== "string" || label.trim() === "") {
      throw new Error(`${path}.label 必须为非空字符串`);
    }
    return {
      label,
      account_count: safeU32(item.account_count, `${path}.account_count`),
    };
  });

  const stocks = values(field(source, "stocks", "市场监控响应"), "市场监控响应.stocks").map((raw, idx) => {
    const path = `市场监控响应.stocks[${idx}]`;
    const item = record(raw, path);
    exact(item, ["code", "last_price", "float_shares", "holder_accounts", "player_shares", "retail_shares", "inst_shares", "hot_shares"], path);
    const wireCode = field(item, "code", path);
    if (typeof wireCode !== "number" || !Number.isSafeInteger(wireCode) || wireCode < 0) {
      throw new Error(`${path}.code 必须是数值 StockId`);
    }
    return {
      code: identity.stockCode(wireCode, `${path}.code`),
      last_price: moneyString(item.last_price, `${path}.last_price`),
      float_shares: safeU32(item.float_shares, `${path}.float_shares`),
      holder_accounts: safeU32(item.holder_accounts, `${path}.holder_accounts`),
      player_shares: safeU32(item.player_shares, `${path}.player_shares`),
      retail_shares: safeU32(item.retail_shares, `${path}.retail_shares`),
      inst_shares: safeU32(item.inst_shares, `${path}.inst_shares`),
      hot_shares: safeU32(item.hot_shares, `${path}.hot_shares`),
    };
  });

  return {
    civil_date: civilDateString(source.civil_date, "市场监控响应.civil_date"),
    trading_day: safeU32(source.trading_day, "市场监控响应.trading_day"),
    phase,
    initial_total_cash,
    current_total_cash: moneyString(source.current_total_cash, "市场监控响应.current_total_cash"),
    current_total_market_value: moneyString(source.current_total_market_value, "市场监控响应.current_total_market_value"),
    total_accounts,
    empty_position_accounts,
    holding_accounts,
    categories,
    position_buckets,
    stocks,
  };
}
