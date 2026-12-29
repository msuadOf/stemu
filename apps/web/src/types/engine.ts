/**
 * Web 边界类型适配层。
 *
 * Rust/serde 数据结构由 ts-rs 生成到 `./generated`；本文件只保留前端惯用别名
 * 与宿主方法契约。修改 Rust 边界类型后运行 `pnpm types:generate`，不要手改生成文件。
 */

// 摄入层已把数值股票 id 译回代码串：视图统一用 Coded* 形态（ADR 0041）。
import type { CodedEvent } from "../host/protocol/stock-identity.ts";
type Event = CodedEvent;
import type { Money } from "./generated/Money";

export type { AccountId } from "./generated/AccountId";
export type { CodedAccountSnap as AccountSnap } from "../host/protocol/stock-identity.ts";
export type { AuctionOrderSnap } from "./generated/AuctionOrderSnap";
export type { BetweenKindDistribution } from "./generated/BetweenKindDistribution";
export type { DailyTradeStats } from "./generated/DailyTradeStats";
export type { EtfConstituentWeight } from "./generated/EtfConstituentWeight";
export type { EtfMarketConfig } from "./generated/EtfMarketConfig";
export type { EtfMarketMakerState } from "./generated/EtfMarketMakerState";
export type { EtfMarketView } from "./generated/EtfMarketView";
export type { FloatAllocation } from "./generated/FloatAllocation";
export type { StabilizationFundConfig } from "./generated/StabilizationFundConfig";
export type { StabilizationFundView } from "./generated/StabilizationFundView";
export type { StabilizationInventoryPolicy } from "./generated/StabilizationInventoryPolicy";
export type { StabilizationMode } from "./generated/StabilizationMode";
export type { StabilizationPreset } from "./generated/StabilizationPreset";
export type { StabilizationState } from "./generated/StabilizationState";
export type { GameConfig } from "./generated/GameConfig";
export type { StrategyMode } from "./generated/StrategyMode";
export type { CodedIntent as Intent } from "../host/protocol/stock-identity.ts";
export type { LimitPrice } from "./generated/LimitPrice";
export type { EngineUpdate } from "./generated/EngineUpdate";
export type { MarketSnap } from "./generated/MarketSnap";
export type { MarketMinuteClose } from "./generated/MarketMinuteClose";
export type { NpcAttentionState } from "./generated/NpcAttentionState";
export type { NpcSetup } from "./generated/NpcSetup";
export type { PositionSnap } from "./generated/PositionSnap";
export type { PublicComparativeAmount } from "./generated/PublicComparativeAmount";
export type { PublicReportAccountingSummary } from "./generated/PublicReportAccountingSummary";
export type { PublicReportBalanceComparison } from "./generated/PublicReportBalanceComparison";
export type { PublicReportBalanceSheet } from "./generated/PublicReportBalanceSheet";
export type { PublicReportCashFlow } from "./generated/PublicReportCashFlow";
export type { PublicReportComparative } from "./generated/PublicReportComparative";
export type { PublicReportEquity } from "./generated/PublicReportEquity";
export type { PublicReportFinancials } from "./generated/PublicReportFinancials";
export type { PublicReportIncome } from "./generated/PublicReportIncome";
export type { PublicReportIncomeColumns } from "./generated/PublicReportIncomeColumns";
export type { PublicReportKind } from "./generated/PublicReportKind";
export type { PublicReportLine } from "./generated/PublicReportLine";
export type { PublicReportNoteItem } from "./generated/PublicReportNoteItem";
export type { PublicReportNoteTarget } from "./generated/PublicReportNoteTarget";
export type { PublicReportNotes } from "./generated/PublicReportNotes";
export type { PublicReportPage } from "./generated/PublicReportPage";
export type { PublicReportQuery } from "./generated/PublicReportQuery";
export type { PublicReportScope } from "./generated/PublicReportScope";
export type { PublicReportSummary } from "./generated/PublicReportSummary";
export type { PublicReportVersionKind } from "./generated/PublicReportVersionKind";
export type { PublicUnavailableReason } from "./generated/PublicUnavailableReason";
export type { RejectionReason } from "./generated/RejectionReason";
export type { SaveSlot } from "./generated/SaveSlot";
export type { SecurityCategory } from "./generated/SecurityCategory";
export type { StockExchange } from "./generated/StockExchange";
export type { SessionSetup } from "./generated/SessionSetup";
export type { Side } from "./generated/Side";
// Snapshot 视图形态 = 摄入层翻译后的 CodedSnapshot（数值 id 已译代码串）。
export type { CodedSnapshot as Snapshot } from "../host/protocol/stock-identity.ts";
export type { StockCode } from "./generated/StockCode";
export type { StockSpec } from "./generated/StockSpec";
export type { StrategyParams } from "./generated/StrategyParams";
export type { TradingPhase } from "./generated/TradingPhase";
export type { WithinKindDistribution } from "./generated/WithinKindDistribution";

/** 金额（分）。 */
export type Cents = Money;
export type EngineEvent = Event;
export type DailyCandleSnap = import("./generated/DailyCandle").DailyCandle;
export type HistoricalStockData = {
  readonly code: import("./generated/StockCode").StockCode;
  readonly daily_candles: readonly DailyCandleSnap[];
  readonly active_daily_candle: DailyCandleSnap | null;
};
export type RestingOrderSnap = import("./generated/Order").Order;
export type PriceLevel = [Cents, number];

export type TradeEvent = Extract<Event, { Trade: unknown }>["Trade"] & { readonly tick?: number };
export type PriceTickEvent = Extract<Event, { PriceTick: unknown }>["PriceTick"];
export type AuctionTickEvent = Extract<Event, { AuctionTick: unknown }>["AuctionTick"];
export type AuctionCompletedEvent = Extract<Event, { AuctionCompleted: unknown }>["AuctionCompleted"];
export type DayBoundaryEvent = Extract<Event, { DayBoundary: unknown }>["DayBoundary"];
export type CivilDateAdvancedEvent = Extract<Event, { CivilDateAdvanced: unknown }>["CivilDateAdvanced"];
export type CompanyDisclosurePublishedEvent = Extract<Event, { CompanyDisclosurePublished: unknown }>["CompanyDisclosurePublished"];
export type IntentRejectedEvent = Extract<Event, { IntentRejected: unknown }>["IntentRejected"];
export type SettlementErrorEvent = Extract<Event, { SettlementError: unknown }>["SettlementError"];
export type OrderCanceledEvent = Extract<Event, { OrderCanceled: unknown }>["OrderCanceled"];
export type OrderAcceptedEvent = Extract<Event, { OrderAccepted: unknown }>["OrderAccepted"];

// ── WASM 句柄 API（apps/web-wasm/pkg/web_wasm.d.ts 镜像）──

export interface WasmApi {
  create_session(setup: import("./generated/SessionSetup").SessionSetup, seed: bigint): number;
  step(handle: number): import("./generated/EngineUpdate").EngineUpdate;
  snapshot(handle: number): import("./generated/Snapshot").Snapshot;
  runtime_snapshot(handle: number): import("./generated/Snapshot").Snapshot;
  tick(handle: number): bigint;
  day(handle: number): number;
  civil_date(handle: number): string;
  end_civil_day(handle: number): import("./generated/EngineUpdate").EngineUpdate;
  public_report_page(
    handle: number,
    query: import("./generated/PublicReportQuery").PublicReportQuery,
  ): import("./generated/PublicReportPage").PublicReportPage;
  public_report_by_id(
    handle: number,
    id: string,
  ): import("./generated/PublicReportSummary").PublicReportSummary;
  player_working_orders(handle: number): readonly import("../host/player-working-orders").PlayerWorkingOrder[];
  query_stock_history(handle: number, code: import("./generated/StockCode").StockCode): HistoricalStockData;
  host_capabilities(): { readonly npcDecisionDiagnostics: boolean };
  calculate_indicators(prices: number[], candles: readonly { high: number; low: number; close: number }[]): import("../market/indicator-results").IndicatorResults;
  npc_decision_trace?(
    handle: number,
    account: bigint,
  ): import("../host/npc-decision-trace").NpcDecisionTraceRecord[];
  enqueue(handle: number, intent: import("./generated/Intent").Intent): void;
  save(handle: number): import("./generated/SaveSlot").SaveSlot;
  restore(slot: import("./generated/SaveSlot").SaveSlot): number;
  restore_json(saveJson: string): number;
  drop_session(handle: number): void;
}
