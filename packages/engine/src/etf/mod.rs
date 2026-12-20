//! 宽基 ETF、做市商与平准基金（国家队）纯逻辑模块。
//!
//! 严格遵守项目三条铁律与大 A 语义：
//! - 金额与价格一律使用定点 `Money`（单位：分），IOPV 采用 `i128` 精确整数运算。
//! - 所有外部配置输入经显式校验返回 `Result`，绝不静默修正或吞错。
//! - 做市商与平准基金均作为真实现货账户走同一订单簿撮合，遵守资金与股份守恒（ADR-0024）。

pub mod custody;
pub mod iopv;
pub mod market_maker;
pub mod stabilization;

use crate::account::StockCode;
use crate::money::Money;

pub use custody::{
    calculate_pcf_iopv, derive_pcf_from_weights, CustodyError, EtfCustodyVault, PcfComponent,
    DEFAULT_BASKET_UNIT_SHARES,
};
pub use iopv::{calculate_iopv, calculate_premium_bp, IopvConstituentInput, IopvError};
pub use market_maker::{
    backed_whole_baskets, compute_hedge_intents, compute_market_maker_quotes,
    compute_market_maker_quotes_with_book, compute_pass_through_constituent_buys,
    compute_pcf_arbitrage_intents, ConstituentPcfSnap, EtfMarketMakerState, HedgeIntent,
    MarketMakerQuotePlan, ARB_TRIGGER_BP,
};
pub use stabilization::{
    evaluate_stabilization_step, StabilizationAction, StabilizationDecision, StabilizationMode,
    StabilizationObservation, StabilizationState,
};

/// 权重基点总和：10000 bp = 100.00%。
pub const ETF_WEIGHT_TOTAL_BP: u32 = 10_000;

/// 宽基 ETF 单只成份股权重配置。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct EtfConstituentWeight {
    /// 成份股代码（必须存在于本局股票池且不得为 ETF 自身）。
    pub code: StockCode,
    /// 权重（基点，10000 = 100%）。
    pub weight_bp: u32,
}

/// 宽基 ETF 与做市商配置（开局固化，随存档保存）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct EtfMarketConfig {
    /// 宽基 ETF 证券代码（如 `"510300"`，须在 `stocks` 中声明为 `BroadMarketEtf`）。
    pub etf_code: StockCode,
    /// 成份股权重表，权重之和必须严格等于 10000 bp。
    pub constituents: Vec<EtfConstituentWeight>,
    /// 做市商双边半点差（基点，例如 15 = 0.15%，合法域 1..=500）。
    pub half_spread_bp: u32,
    /// 做市商单边挂单份数（须为 100 的正整数倍）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub quote_order_qty: u64,
    /// 库存偏离倾斜系数（基点，例如 50 = 满偏离时中价偏移 0.50%，合法域 0..=500）。
    pub inventory_skew_bp: u32,
    /// 是否开启成份股联动对冲（将 ETF 的净买压/卖压传导至一篮子成份股）。
    pub hedging_enabled: bool,
    /// 做市商专户初始现金（分，必须 > 0）。
    pub market_maker_initial_cash: Money,
    /// 做市商专户初始 ETF 底仓份数（须为 100 的正整数倍，且不超过 ETF 流通盘）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub market_maker_initial_etf_shares: u64,
}

/// 平准基金干预强度预设。
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, ts_rs::TS,
)]
#[ts(export)]
pub enum StabilizationPreset {
    /// 温和：较大偏离才出手，单日预算克制。
    Mild,
    /// 标准：均衡的逆周期托底与过热降温。
    #[default]
    Standard,
    /// 强力：较早介入托底与抑涨，单日预算更充裕。
    Strong,
    /// 自定义参数。
    Custom,
}

/// 平准基金仓位策略（开局可选）。
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, ts_rs::TS,
)]
#[ts(export)]
pub enum StabilizationInventoryPolicy {
    /// 逆周期持现（默认）：高位卖出后现金沉淀为储备，绝不在高位回补，待下次暴跌再托底。
    #[default]
    CounterCyclicalHoldCash,
    /// 高位回补底仓：市场企稳（非急跌、非过热）且持仓低于 `target_shares` 时，温和分批买回至目标底仓。
    RebalanceToTarget,
}

/// 无限资金模式下平准基金初始流动性专户规模（50 万亿元 = 5e15 分）。
///
/// 兼顾三项约束：
/// 1. 严格小于 JavaScript `Number.MAX_SAFE_INTEGER`（9.007e15）与 Rust `i64::MAX`，避免跨 WASM/JSON 精度丢失；
/// 2. 仍记入平准基金独立账户并计入 `initial_total_cash`，全市场现金守恒审计 100% 精确；
/// 3. 配合 `unlimited_cash = true` 解除单日买入上限，即使连续千日托底也不会耗尽资金。
pub const STABILIZATION_UNLIMITED_INITIAL_CASH_CENTS: i64 = 5_000_000_000_000_000;

/// 无限资金模式下计算单拍比例切片的参考资金基准（100 亿元 = 1e12 分），
/// 避免直接按 50 万亿元基数导致单拍下单量畸大。
pub const STABILIZATION_UNLIMITED_REFERENCE_CASH_CENTS: i64 = 1_000_000_000_000;

fn is_false(value: &bool) -> bool {
    !*value
}

/// 平准基金（国家队）配置（开局固化，随存档保存）。
///
/// 绑定已启用的宽基 ETF，通过做市商成份股联动对冲将流动性传导至大盘；
/// 支持在开局选择“逆周期持现（高位不回补）”或“高位回补底仓”策略。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct StabilizationFundConfig {
    /// 操作标的（必须与已启用的 `etf_market.etf_code` 一致）。
    pub target_code: StockCode,
    /// 平准基金初始现金储备（分，必须 > 0）。
    pub initial_cash: Money,
    /// 平准基金初始 ETF 底仓份数（可为 0；非 0 时须为 100 的整数倍）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub initial_shares: u64,
    /// 预设档位标记（用于前端展示与默认参数组）。
    pub preset: StabilizationPreset,
    /// 仓位策略（逆周期持现 vs 高位企稳回补至目标底仓）。
    #[serde(default)]
    pub inventory_policy: StabilizationInventoryPolicy,
    /// 目标底仓份数（`RebalanceToTarget` 策略必填且须为 100 的正整数倍）。
    #[serde(default, with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub target_shares: u64,
    /// 日内急跌托底阈值（负基点，如 -250 = -2.50%）。
    pub intraday_drop_trigger_bp: i32,
    /// 相对中期均价锚超跌托底阈值（负基点，如 -600 = -6.00%）。
    pub anchor_drop_trigger_bp: i32,
    /// 日内急涨降温阈值（正基点，如 +300 = +3.00%）。
    pub intraday_surge_trigger_bp: i32,
    /// 相对中期均价锚过热降温阈值（正基点，如 +800 = +8.00%）。
    pub anchor_surge_trigger_bp: i32,
    /// 滞回退出缓冲带（基点，必须 > 0 且小于触发阈值绝对值，防边界抖动）。
    pub hysteresis_exit_bp: u32,
    /// 单日最大干预预算占比（基点，1..=10000，相对当日可用现金/库存，防一拍打光子弹）。
    pub max_daily_budget_bp: u32,
    /// 降温卖出时是否启用成本保护（现价低于自身持仓均价时不砸盘卖出）。
    pub protect_cost_on_sell: bool,
    /// 是否启用无限资金模式（不设单日买入总额上限，初始划拨 50 万亿元流动性池；缺席默认 false）。
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub unlimited_cash: bool,
}

impl StabilizationFundConfig {
    /// 按预设构造推荐的平准基金参数。
    pub fn from_preset(
        target_code: StockCode,
        preset: StabilizationPreset,
        initial_cash: Money,
        initial_shares: u64,
    ) -> Self {
        match preset {
            StabilizationPreset::Mild => Self {
                target_code,
                initial_cash,
                initial_shares,
                preset,
                inventory_policy: StabilizationInventoryPolicy::CounterCyclicalHoldCash,
                target_shares: initial_shares,
                intraday_drop_trigger_bp: -350,
                anchor_drop_trigger_bp: -800,
                intraday_surge_trigger_bp: 400,
                anchor_surge_trigger_bp: 1000,
                hysteresis_exit_bp: 100,
                max_daily_budget_bp: 1500,
                protect_cost_on_sell: true,
                unlimited_cash: false,
            },
            StabilizationPreset::Standard | StabilizationPreset::Custom => Self {
                target_code,
                initial_cash,
                initial_shares,
                preset,
                inventory_policy: StabilizationInventoryPolicy::CounterCyclicalHoldCash,
                target_shares: initial_shares,
                intraday_drop_trigger_bp: -250,
                anchor_drop_trigger_bp: -600,
                intraday_surge_trigger_bp: 300,
                anchor_surge_trigger_bp: 800,
                hysteresis_exit_bp: 80,
                max_daily_budget_bp: 2500,
                protect_cost_on_sell: true,
                unlimited_cash: false,
            },
            StabilizationPreset::Strong => Self {
                target_code,
                initial_cash,
                initial_shares,
                preset,
                inventory_policy: StabilizationInventoryPolicy::CounterCyclicalHoldCash,
                target_shares: initial_shares,
                intraday_drop_trigger_bp: -150,
                anchor_drop_trigger_bp: -400,
                intraday_surge_trigger_bp: 220,
                anchor_surge_trigger_bp: 600,
                hysteresis_exit_bp: 60,
                max_daily_budget_bp: 3500,
                protect_cost_on_sell: true,
                unlimited_cash: false,
            },
        }
    }
}

/// 快照中公开的 ETF 参考净值、托管专户与做市视图。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct EtfMarketView {
    /// ETF 证券代码。
    pub code: StockCode,
    /// 实时参考净值（IOPV，分，由托管篮子 PCF 精确计算）。
    pub iopv: Money,
    /// 当前折溢价率（基点，正=溢价，负=折价）。
    pub premium_bp: i32,
    /// 做市商当前 ETF 库存份数。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub market_maker_inventory: u64,
    /// 是否开启成份股联动对冲（向后兼容保留字段；实物申赎架构下恒为 true）。
    pub hedging_enabled: bool,
    /// 当前已发行并由托管专户 100% 足额抵押的 ETF 总份数（u64，解除 42.94 亿份硬顶）。
    #[serde(default, with = "crate::orderbook::js_safe_opt_u64")]
    #[ts(optional, type = "number")]
    pub issued_shares: Option<u64>,
    /// 1 个标准申赎篮子对应的 ETF 份数。
    #[serde(default, with = "crate::orderbook::js_safe_opt_u64")]
    #[ts(optional, type = "number")]
    pub basket_unit_shares: Option<u64>,
    /// 累计一级市场申购篮子数。
    #[serde(default, with = "crate::orderbook::js_safe_opt_u64")]
    #[ts(optional, type = "number")]
    pub total_created_baskets: Option<u64>,
    /// 累计一级市场赎回篮子数。
    #[serde(default, with = "crate::orderbook::js_safe_opt_u64")]
    #[ts(optional, type = "number")]
    pub total_redeemed_baskets: Option<u64>,
    /// 托管专户实时锁仓的各成份股股数明细。
    #[serde(default)]
    #[ts(optional)]
    pub pcf: Option<Vec<PcfComponent>>,
}

/// 快照中公开的平准基金（国家队）状态视图。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct StabilizationFundView {
    /// 操作标的（宽基 ETF 代码）。
    pub target_code: StockCode,
    /// 当前运行态（观望 / 托底中 / 降温中）。
    pub mode: StabilizationMode,
    /// 是否处于“过热但可卖库存已空”的触顶提示状态。
    pub inventory_exhausted: bool,
    /// 中期锚定基准价（分）。
    pub anchor_price: Money,
    /// 剩余可用现金储备（分）。
    pub cash: Money,
    /// 当前持有总份额（份）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub shares: u64,
    /// 当前可卖份额（已扣 T+1 锁定，份）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub sellable_shares: u64,
    /// 持仓均价（分；空仓时为 None）。
    #[ts(optional)]
    pub avg_cost: Option<Money>,
    /// 当日已执行买入额（分）。
    pub daily_buy_amount: Money,
    /// 当日已执行卖出额（分）。
    pub daily_sell_amount: Money,
    /// 累计买入额（分）。
    pub total_buy_amount: Money,
    /// 累计卖出额（分）。
    pub total_sell_amount: Money,
}
