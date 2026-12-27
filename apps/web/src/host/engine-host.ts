import type {
  PublicReportPage,
  PublicReportQuery,
  PublicReportSummary,
  StockCode,
  HistoricalStockData,
} from "../types/engine";
import type { CodedIntent, CodedSnapshot } from "./protocol/stock-identity.ts";
import type { HostFailure, HostUpdate } from "./host-update.ts";
import type { NpcDecisionTraceRecord } from "./npc-decision-trace.ts";
import type { DayTickTiming } from "../types/generated/DayTickTiming.ts";
import type { SnapshotDayTiming } from "../types/generated/SnapshotDayTiming.ts";
import type { PausePreferences } from "../types/generated/PausePreferences.ts";
import type { PlayerWorkingOrder } from "./player-working-orders.ts";
import type { IndicatorInput, IndicatorResults } from "../components/indicator-results.ts";
import type { InitialAllocation } from "./initial-allocation.ts";
import type { MarketMonitorSnapshot } from "./market-monitor.ts";
import type { MarketHistoryRequest, MarketHistoryPage } from "./market-history.ts";
import type { CurrentMinuteHistoryRequest, CurrentMinuteHistoryResponse } from "./current-minute-history.ts";
import type { PersonalTradeHistoryRequest, PersonalTradeHistoryPage } from "./personal-trade-history.ts";
import type { CompanyCapabilities } from "../types/generated/CompanyCapabilities.ts";
import type { PeriodChangeExplanation } from "../types/generated/PeriodChangeExplanation.ts";
import type { OwnerRightsOfferingView } from "./company-contract-views.ts";
import type { AccountDividendTaxStatusView, DividendTaxOutstandingView, FlatWithholdingReceipt } from "./dividend-tax.ts";
import type { CompanyWriteCommands } from "./company-write.ts";
import type { NewGameFeatureSupport } from "./new-game-features.ts";
export type { MarketHistoryRequest, MarketHistoryPage };
export type { CurrentMinuteHistoryRequest, CurrentMinuteHistoryResponse };
export type { PersonalTradeHistoryRequest, PersonalTradeHistoryPage };

export type RequestedSpeed =
  | { mode: "fixed"; multiplier: number }
  | { mode: "fastest" };

export interface SpeedMetrics {
  requested: RequestedSpeed;
  actual_multiplier: number | null;
  sample_duration_ms: number;
  sample_ticks: number;
  running: boolean;
}

export type DeliveryMode = "push" | "pull";

/** 指标源能力面：宿主按指标名声明 Rust 侧是否可算；前端源能力由 indicator-source-policy 固定。 */
export interface IndicatorCapabilities {
  readonly intradayAverage: boolean;
  readonly macd: boolean;
  readonly priceKdj: boolean;
  readonly candleKdj: boolean;
}

/** Rust 分时均价单点输入：真实累计成交额（分）、成交笔数与成交股数。 */
export interface IntradayAverageInput {
  readonly turnoverCents: string;
  readonly tradeCount: number;
  readonly volumeShares: number;
}

/** Rust 分时均价单点结果：回传经宿主核对的累计额与量，供前端换算均价。 */
export interface IntradayAverageResult {
  readonly turnoverCents: string;
  readonly volumeShares: number;
}

/** Rust 分时均价曲线请求：seriesKey 标识幂等去重，samples 为按时间排序的累计样本。 */
export interface IntradayAverageCurveInput {
  readonly seriesKey: string;
  readonly samples: readonly IntradayAverageInput[];
}

/** 本人成交确认视图（W3 视图词表：六位代码串——wire 数值 StockId 在 host 归一层翻译，ADR-0041）。 */
export interface PersonalTradeConfirmation {
  readonly receipt_id: string;
  readonly civil_date: string;
  readonly code: StockCode;
  readonly side: "Buy" | "Sell";
  readonly price: string;
  readonly quantity_shares: number;
  readonly gross: string;
  readonly actual_fees: {
    readonly commission: string;
    readonly stamp_tax: string;
    readonly transfer_fee: string;
  };
}

export interface HostCapabilities {
  deliveryModes: readonly DeliveryMode[];
  targetUiHz: number;
  sharedMemory: boolean;
  reconnect: boolean;
  publicCompanyReports: boolean;
  npcDecisionDiagnostics: boolean;
  /** 指标源能力面（W3）：宿主按指标名声明 Rust 侧是否可算；分时均价走引擎纯函数面。
   *  可选字段——缺省表示该宿主明确不支持（消费点按全 false 处理并显式提示，不静默回退）；
   *  远程/Tauri 宿主的服务端能力面在对应查询通道批次扩展后转为必填。 */
  readonly indicatorCapabilities?: IndicatorCapabilities;
  /** 个人交割历史查询能力（W3）：本地 WASM 宿主为 true；缺省=明确不支持。 */
  readonly personalTradeHistory?: boolean;
  /** 新局可选功能声明（engine `new_game_feature_support`）；缺省 = 宿主未声明，设置菜单禁用全部高级选项。 */
  readonly newGameFeatures?: NewGameFeatureSupport;
}

/** 各部署宿主必须遵守的异步应用层契约。 */
export interface EngineHost {
  start(
    onUpdate: (update: HostUpdate) => void | boolean,
    onFatalError?: (failure: HostFailure) => void,
  ): Promise<void>;
  readonly capabilities: HostCapabilities;
  stop(): Promise<void>;
  dispose(): Promise<void>;
  /** 仅浏览器本地新局支持。开始后日结暂存到独立租约，交付前不会改写原快速槽。 */
  beginInitialization?(): Promise<void>;
  /** 完整预演结束并暂停后，将最新日结与历史页原子发布到快速槽。 */
  commitInitialization?(): Promise<void>;
  /** 排在权威已提交的日终候选之后；由独立存储任务回复。 */
  waitCheckpointIdle?(): Promise<void>;
  /** 本地权威快槽读取；只有明确不存在才返回 null。 */
  readQuickArchive?(): Promise<unknown>;
  setSpeed(multiplier: number): Promise<void>;
  setPausePreferences(preferences: PausePreferences): Promise<void>;
  /** 预约 tick 步长与竞价窗口切换（日内对齐颗粒度后热切换，配置同步写入存档）。 */
  setNextDayTickTiming?(timing: DayTickTiming): Promise<SnapshotDayTiming & { readonly persisted_to_save?: boolean }>;
  /** 订阅日内热切换后的权威 `SnapshotDayTiming` 变更通知。 */
  onDayTimingChanged?(listener: (timing: SnapshotDayTiming) => void): () => void;
  /** 所有部署宿主都必须返回同形的权威 tick/现实秒采样；通信方式对 UI 透明。 */
  readSpeedMetrics(): Promise<SpeedMetrics>;
  /** 仅远程宿主提供；缺省表示该宿主没有网络 Publisher。 */
  getDeliveryMode?(): DeliveryMode;
  setDeliveryMode?(mode: DeliveryMode): void;
  submitIntent(intent: CodedIntent): Promise<void>;
  snapshot(): CodedSnapshot;
  tick(): number;
  day(): number;
  civilDate?(): Promise<string>;
  endCivilDay?(): Promise<void>;
  /** 显式刷新 OnDemand runtime 并发布权威基线，不推进 tick 或 seq；缺省表示宿主不支持。 */
  flushRuntimeSync?(): Promise<void>;
  /** Captures the latest completed day, or the exact completed CivilUpdate candidate when keyed. */
  save(candidate?: { readonly seq: number; readonly settledDate: string }): Promise<unknown>;
  refreshBaseline(): Promise<void>;
  playerWorkingOrders(): Promise<readonly PlayerWorkingOrder[]>;
  queryStockHistory(code: StockCode): Promise<HistoricalStockData>;
  initialAllocation(): Promise<InitialAllocation>;
  /** 每日更新一次的市场内部状态监控快照（全市场资金、空仓人数、持仓分布与分股持仓）。 */
  marketMonitor?(): Promise<MarketMonitorSnapshot>;
  calculateIndicators(input: IndicatorInput): Promise<IndicatorResults>;
  /** W3 查询面（本地 WASM 宿主实装；Tauri/远程宿主在对应通道批次前显式抛错，不静默回退）。 */
  queryMarketHistory(request: MarketHistoryRequest): Promise<MarketHistoryPage>;
  queryCurrentMinuteHistory(request: CurrentMinuteHistoryRequest): Promise<CurrentMinuteHistoryResponse>;
  queryPersonalTradeHistory(request: PersonalTradeHistoryRequest): Promise<PersonalTradeHistoryPage>;
  queryPersonalTradeConfirmations(beforeReceipt?: string | null): Promise<readonly PersonalTradeConfirmation[]>;
  calculateIntradayAverage(input: IntradayAverageInput): Promise<IntradayAverageResult | null>;
  calculateIntradayAverageCurve(input: IntradayAverageCurveInput): Promise<readonly (IntradayAverageResult | null)[]>;
  /** 恢复提交后、发布新基线或恢复运行前通知；后续失败不撤销已提交的恢复。 */
  load(slot: unknown, onRestored?: () => void): Promise<void>;
  queryPublicReports?(query: PublicReportQuery): Promise<PublicReportPage>;
  /** 公司代码经当前实际目录解析；本人由宿主会话身份确定，调用者不能指定账户。 */
  queryCompanyPeriodExplanation?(companyCode: string, periodEnd: string): Promise<PeriodChangeExplanation>;
  queryCompanyCapabilities?(companyCode: string): Promise<CompanyCapabilities>;
  queryAccountDividendTaxStatus?(): Promise<AccountDividendTaxStatusView>;
  queryDividendTaxOutstandingViews?(): Promise<readonly DividendTaxOutstandingView[]>;
  queryOwnerFlatWithholdingReceipts?(): Promise<readonly FlatWithholdingReceipt[]>;
  subscribeRightsOffering?(eventId: string, requestedShares: string): Promise<import("./rights-subscription.ts").RightsSubscriptionReceipt>;
  queryOwnerRightsOfferings?(): Promise<readonly OwnerRightsOfferingView[]>;
  /** 公司写能力按部署宿主接线；本人由可信会话身份决定，ack 不等于未来付款或更正完成。 */
  proposePlayerCompanyAction?: CompanyWriteCommands["proposePlayerCompanyAction"];
  enqueueReportCorrection?: CompanyWriteCommands["enqueueReportCorrection"];
  cancelReportCorrection?: CompanyWriteCommands["cancelReportCorrection"];
  publicReportById?(id: string): Promise<PublicReportSummary>;
  npcDecisionTrace?(account: number): Promise<readonly NpcDecisionTraceRecord[]>;
}
