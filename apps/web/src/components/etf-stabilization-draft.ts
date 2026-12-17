import type {
  EtfConstituentWeight,
  EtfMarketConfig,
  SessionSetup,
  StabilizationFundConfig,
  StabilizationInventoryPolicy,
  StabilizationPreset,
  StockSpec,
} from "../types/engine.ts";

/** 仿真时间步长预设：每 tick 对应的交易时间粒度。 */
export type SimulationTickGranularity = "1s" | "10s" | "1m";

export const DEFAULT_BROAD_ETF_CODE = "510300";
export const DEFAULT_BROAD_ETF_NAME = "全市场宽基ETF";

export interface EtfStabilizationDraft {
  /** 是否启用全市场宽基 ETF（510300）与做市商。 */
  readonly etfEnabled: boolean;
  /** 是否开启做市商成份股联动对冲（将 ETF 净买压/卖压传导至大盘个股）。 */
  readonly hedgingEnabled: boolean;
  /** 是否启用平准基金（国家队）；绑定宽基 ETF。 */
  readonly stabilizationEnabled: boolean;
  /** 平准基金干预强度预设。 */
  readonly stabilizationPreset: Exclude<StabilizationPreset, "Custom">;
  /** 平准基金仓位策略（逆周期持现不回补 vs 高位企稳回补至目标底仓）。 */
  readonly stabilizationInventoryPolicy: StabilizationInventoryPolicy;
  /** 仿真时间粒度（默认 1 秒/tick；1 分钟/tick 为快节奏模式）。 */
  readonly tickGranularity: SimulationTickGranularity;
}

export const DEFAULT_ETF_STABILIZATION_DRAFT: EtfStabilizationDraft = {
  etfEnabled: false,
  hedgingEnabled: true,
  stabilizationEnabled: false,
  stabilizationPreset: "Standard",
  stabilizationInventoryPolicy: "CounterCyclicalHoldCash",
  tickGranularity: "1s",
};

export const TICK_GRANULARITY_SPECS: Record<
  SimulationTickGranularity,
  { readonly ticks_per_day: number; readonly auction_ticks: number; readonly closing_auction_ticks: number }
> = {
  "1s": { ticks_per_day: 15_300, auction_ticks: 900, closing_auction_ticks: 180 },
  "10s": { ticks_per_day: 1_530, auction_ticks: 90, closing_auction_ticks: 18 },
  "1m": { ticks_per_day: 255, auction_ticks: 15, closing_auction_ticks: 3 },
};

/** 构造默认宽基 ETF 的证券规格（0.01 元游戏简化最小价位、10% 涨跌幅、免印花税）。 */
export function buildDefaultBroadEtfSpec(): StockSpec {
  return {
    code: DEFAULT_BROAD_ETF_CODE,
    exchange: "Shanghai",
    initial_price: "400",
    category: "BroadMarketEtf",
    limit_pct: 0.1,
    tick: "1",
    total_shares: "5000000000",
    float_shares: 2_000_000_000,
  };
}

/**
 * 按非 ETF 成份股的初始流通市值（initial_price × float_shares）计算基点权重，
 * 保证所有成份股权重之和精确等于 10000 bp。
 */
export function computeConstituentWeightsBp(stocks: readonly StockSpec[]): EtfConstituentWeight[] {
  const constituents = stocks.filter((s) => s.category !== "BroadMarketEtf");
  if (constituents.length === 0) {
    throw new Error("启用宽基 ETF 时股票池至少需要一只非 ETF 成份股");
  }
  const caps = constituents.map((s) => {
    const price = BigInt(s.initial_price);
    const shares = BigInt(s.float_shares > 0 ? s.float_shares : 1);
    return price > 0n ? price * shares : 1n;
  });
  const totalCap = caps.reduce((acc, cap) => acc + cap, 0n);
  let remaining = 10_000;
  return constituents.map((s, index) => {
    if (index === constituents.length - 1) {
      return { code: s.code, weight_bp: remaining };
    }
    const raw = Number((caps[index] * 10_000n) / totalCap);
    const weight = Math.max(1, Math.min(raw, remaining - (constituents.length - 1 - index)));
    remaining -= weight;
    return { code: s.code, weight_bp: weight };
  });
}

function buildStabilizationConfig(
  etfCode: string,
  preset: Exclude<StabilizationPreset, "Custom">,
  inventoryPolicy: StabilizationInventoryPolicy,
): StabilizationFundConfig {
  const initial_cash = "1000000000000"; // 100 亿元储备资金（分）
  const initial_shares = 100_000_000; // 1 亿份初始 ETF 底仓
  const target_shares = initial_shares;
  switch (preset) {
    case "Mild":
      return {
        target_code: etfCode,
        initial_cash,
        initial_shares,
        preset,
        inventory_policy: inventoryPolicy,
        target_shares,
        intraday_drop_trigger_bp: -350,
        anchor_drop_trigger_bp: -800,
        intraday_surge_trigger_bp: 400,
        anchor_surge_trigger_bp: 1000,
        hysteresis_exit_bp: 100,
        max_daily_budget_bp: 1500,
        protect_cost_on_sell: true,
      };
    case "Strong":
      return {
        target_code: etfCode,
        initial_cash,
        initial_shares,
        preset,
        inventory_policy: inventoryPolicy,
        target_shares,
        intraday_drop_trigger_bp: -150,
        anchor_drop_trigger_bp: -400,
        intraday_surge_trigger_bp: 220,
        anchor_surge_trigger_bp: 600,
        hysteresis_exit_bp: 60,
        max_daily_budget_bp: 3500,
        protect_cost_on_sell: true,
      };
    case "Standard":
    default:
      return {
        target_code: etfCode,
        initial_cash,
        initial_shares,
        preset: "Standard",
        inventory_policy: inventoryPolicy,
        target_shares,
        intraday_drop_trigger_bp: -250,
        anchor_drop_trigger_bp: -600,
        intraday_surge_trigger_bp: 300,
        anchor_surge_trigger_bp: 800,
        hysteresis_exit_bp: 80,
        max_daily_budget_bp: 2500,
        protect_cost_on_sell: true,
      };
  }
}

/** 将宽基 ETF、平准基金与时间步长草稿写入新局 SessionSetup。 */
export function applyEtfStabilizationDraft(
  setup: SessionSetup,
  draft: EtfStabilizationDraft,
): SessionSetup {
  if (draft.stabilizationEnabled && !draft.etfEnabled) {
    throw new Error("启用平准基金（国家队）时必须同时启用宽基 ETF");
  }

  const timing = TICK_GRANULARITY_SPECS[draft.tickGranularity];
  const baseStocks = setup.stocks.filter((s) => s.code !== DEFAULT_BROAD_ETF_CODE);
  const { etf_market: _prevEtf, stabilization_fund: _prevStab, ...rest } = setup;

  if (!draft.etfEnabled) {
    return {
      ...rest,
      stocks: baseStocks,
      ticks_per_day: timing.ticks_per_day,
      auction_ticks: timing.auction_ticks,
      closing_auction_ticks: timing.closing_auction_ticks,
    };
  }

  const etfSpec = buildDefaultBroadEtfSpec();
  const stocks = [...baseStocks, etfSpec];
  const constituents = computeConstituentWeightsBp(baseStocks);
  const etfMarket: EtfMarketConfig = {
    etf_code: DEFAULT_BROAD_ETF_CODE,
    constituents,
    half_spread_bp: 15,
    quote_order_qty: 50_000,
    inventory_skew_bp: 50,
    hedging_enabled: draft.hedgingEnabled,
    market_maker_initial_cash: "500000000000", // 50 亿元做市资金（分）
    market_maker_initial_etf_shares: 200_000_000, // 2 亿份做市底仓
  };

  if (!draft.stabilizationEnabled) {
    return {
      ...rest,
      stocks,
      ticks_per_day: timing.ticks_per_day,
      auction_ticks: timing.auction_ticks,
      closing_auction_ticks: timing.closing_auction_ticks,
      etf_market: etfMarket,
    };
  }

  return {
    ...rest,
    stocks,
    ticks_per_day: timing.ticks_per_day,
    auction_ticks: timing.auction_ticks,
    closing_auction_ticks: timing.closing_auction_ticks,
    etf_market: etfMarket,
    stabilization_fund: buildStabilizationConfig(
      DEFAULT_BROAD_ETF_CODE,
      draft.stabilizationPreset,
      draft.stabilizationInventoryPolicy,
    ),
  };
}

/** 从现有 SessionSetup 反推出草稿状态。 */
export function etfStabilizationDraftOf(setup: SessionSetup): EtfStabilizationDraft {
  const tickGranularity: SimulationTickGranularity =
    setup.ticks_per_day <= 300 ? "1m" : setup.ticks_per_day <= 2000 ? "10s" : "1s";
  const etfEnabled = setup.etf_market !== undefined;
  const hedgingEnabled = setup.etf_market?.hedging_enabled ?? true;
  const stabilizationEnabled = etfEnabled && setup.stabilization_fund !== undefined;
  const rawPreset = setup.stabilization_fund?.preset;
  const stabilizationPreset: Exclude<StabilizationPreset, "Custom"> =
    rawPreset === "Mild" || rawPreset === "Strong" ? rawPreset : "Standard";
  const stabilizationInventoryPolicy: StabilizationInventoryPolicy =
    setup.stabilization_fund?.inventory_policy === "RebalanceToTarget"
      ? "RebalanceToTarget"
      : "CounterCyclicalHoldCash";
  return {
    etfEnabled,
    hedgingEnabled,
    stabilizationEnabled,
    stabilizationPreset,
    stabilizationInventoryPolicy,
    tickGranularity,
  };
}
