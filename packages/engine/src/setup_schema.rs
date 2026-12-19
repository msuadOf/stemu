//! 游戏初始化设置的后端驱动 Schema 与解析器（Single Source of Truth）。
//!
//! 设计目标：
//! 1. 所有初始化选项的分组、文案、控件种类（开关、分段单选、单选列表、下拉、多选、文本、日期、数值、提示条、信息表）、
//!    默认值、条件显隐、宿主禁用原因与快捷预设，均由本模块统一声明；
//! 2. 前端作为通用渲染器，只负责样式与控件渲染，不硬编码具体业务选项；
//! 3. 用户填写的通用 `BTreeMap<String, SetupFieldValue>` 交回本模块校验并解析为权威 `SessionSetup`，
//!    后续新增初始化选项只需修改本文件，无需修改前端；
//! 4. 严格防御式校验：未知字段、类型不匹配、非法取值或宿主不支持的选项均显式返回结构化错误，绝不静默回退。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::accounting::{
    AccountingAmount, IncomeTaxPolicy, JournalLine, LedgerAccountId, PostingSide, TaxPolicy,
    VatPolicy,
};
use crate::calendar::CivilDate;
use crate::company::cash_dividend_tax::CashDividendTaxMode;
use crate::company::config::CompanySystemConfig;
use crate::company::simple::period::{
    AnnualTrendConfig, PeriodGenerationParameters, PeriodNoiseConfig, PeriodVariableExpenseRule,
    SettlementCycle,
};
use crate::company::simple::{
    SimpleBookDisplayConfig, SimpleCompanyConfig, SimpleCompanyPreferences, SimpleConfig,
    SimpleEnvironmentConfig, SimpleFinanceConfig, SimpleSummaryRule,
};
use crate::company::{CompanyId, CompanyKind};
use crate::etf::{
    EtfConstituentWeight, EtfMarketConfig, StabilizationFundConfig, StabilizationInventoryPolicy,
    StabilizationPreset,
};
use crate::features::{new_game_feature_support, FeatureSupport, NewGameFeatureSupport};
use crate::information::{
    MonthlyReportDelay, MonthlyReportPreset, MonthlyReportSchedule, ReportFrequency,
};
use crate::money::Money;
use crate::session::{
    BetweenKindDistribution, FloatAllocation, SecurityCategory, SessionSetup, StockExchange,
    StockSpec, WithinKindDistribution,
};
use crate::StockCode;

/// 当前初始化设置 Schema 契约版本。
pub const SETUP_SCHEMA_VERSION: u32 = 1;

/// 默认宽基 ETF 证券代码（沪市宽基 ETF 语义）。
pub const DEFAULT_BROAD_ETF_CODE: &str = "510300";

/// 现行中国大陆 A 股卖出印花税率（千分之 0.5 = 0.0005，2023-08-28 起实施）。
pub const ASHARE_STAMP_TAX_RATE: f64 = 0.0005;

/// 默认公司系统预设标识。
pub const DEFAULT_COMPANY_PRESET_ID: &str = "web-default-2026-12-15";

const MAX_RATE_PCT: f64 = 10.0;
const STANDARD_MIN_COMMISSION_CENTS: i64 = 500;
const MAX_COMMISSION_MIN_CENTS: i64 = 10_000_000;

/// 通用初始化字段值（显式类型标签，避免前后端隐式类型转换）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
#[ts(export)]
pub enum SetupFieldValue {
    Bool(bool),
    String(String),
    Number(f64),
    StringList(Vec<String>),
}

/// 声明式条件表达式，用于字段显隐与条件禁用。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "op", rename_all = "snake_case")]
#[ts(export)]
pub enum SetupCondition {
    Equals {
        field_id: String,
        value: SetupFieldValue,
    },
    NotEquals {
        field_id: String,
        value: SetupFieldValue,
    },
    Contains {
        field_id: String,
        item: String,
    },
    All {
        conditions: Vec<SetupCondition>,
    },
    Any {
        conditions: Vec<SetupCondition>,
    },
}

/// 条件禁用规则：条件满足时禁用字段并展示原因。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetupConditionalReason {
    pub condition: SetupCondition,
    pub reason: String,
}

/// 提示条语义级别。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SetupNoticeTone {
    Info,
    Warning,
}

/// 单选 / 多选 / 下拉控件的候选项。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetupFieldOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disabled_reason: Option<String>,
}

/// 前端通用渲染器支持的字段控件种类（可扩展）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum SetupFieldKind {
    /// 布尔开关（ToggleSwitch）
    Toggle,
    /// 少量互斥分段单选（Segmented）
    Segmented { options: Vec<SetupFieldOption> },
    /// 带详细说明的单选列表（Radio）
    Radio { options: Vec<SetupFieldOption> },
    /// 下拉单选（Select）
    Select { options: Vec<SetupFieldOption> },
    /// 多选复选框/标签组（MultiSelect）
    MultiSelect {
        options: Vec<SetupFieldOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        min_selected: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        max_selected: Option<u32>,
    },
    /// 自由文本填空（Text）
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        max_length: Option<u32>,
    },
    /// 公历日期输入（Date）
    Date {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        min: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        max: Option<String>,
    },
    /// 数值输入（Number）
    Number {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        min: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        max: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        step: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        unit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        placeholder: Option<String>,
    },
    /// 只读提示/警告条（Notice）
    Notice { tone: SetupNoticeTone, text: String },
    /// 只读信息表格（InfoTable）
    InfoTable {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
}

/// 单个初始化设置字段描述。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetupField {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hint: Option<String>,
    pub widget: SetupFieldKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_value: Option<SetupFieldValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub visible_when: Option<SetupCondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disabled_when: Option<SetupConditionalReason>,
}

/// 分组级快捷预设（点击后由前端通用合并进当前表单值）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetupGroupPreset {
    pub id: String,
    pub label: String,
    pub values: BTreeMap<String, SetupFieldValue>,
}

/// 初始化设置分组描述。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetupGroup {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    pub collapsible: bool,
    pub default_collapsed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<SetupGroupPreset>,
    pub fields: Vec<SetupField>,
}

/// 完整初始化设置 Schema。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetupSchema {
    pub schema_version: u32,
    pub title: String,
    pub description: String,
    pub groups: Vec<SetupGroup>,
}

/// 解析与校验失败时返回给前端的结构化错误。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SetupValidationError {
    pub message: String,
    pub field_errors: BTreeMap<String, String>,
}

impl std::fmt::Display for SetupValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for SetupValidationError {}

impl SetupValidationError {
    fn single(field_id: impl Into<String>, message: impl Into<String>) -> Self {
        let message = message.into();
        let mut field_errors = BTreeMap::new();
        field_errors.insert(field_id.into(), message.clone());
        Self {
            message,
            field_errors,
        }
    }

    fn form(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            field_errors: BTreeMap::new(),
        }
    }
}

fn feature_disabled_reason(support: &FeatureSupport) -> Option<String> {
    match support {
        FeatureSupport::Supported => None,
        FeatureSupport::Unsupported { reason } => Some(reason.clone()),
    }
}

fn eq_bool(field_id: &str, value: bool) -> SetupCondition {
    SetupCondition::Equals {
        field_id: field_id.to_owned(),
        value: SetupFieldValue::Bool(value),
    }
}

fn eq_str(field_id: &str, value: &str) -> SetupCondition {
    SetupCondition::Equals {
        field_id: field_id.to_owned(),
        value: SetupFieldValue::String(value.to_owned()),
    }
}

fn neq_str(field_id: &str, value: &str) -> SetupCondition {
    SetupCondition::NotEquals {
        field_id: field_id.to_owned(),
        value: SetupFieldValue::String(value.to_owned()),
    }
}

fn opt(value: &str, label: &str) -> SetupFieldOption {
    SetupFieldOption {
        value: value.to_owned(),
        label: label.to_owned(),
        hint: None,
        disabled_reason: None,
    }
}

fn opt_hint(
    value: &str,
    label: &str,
    hint: &str,
    disabled_reason: Option<String>,
) -> SetupFieldOption {
    SetupFieldOption {
        value: value.to_owned(),
        label: label.to_owned(),
        hint: Some(hint.to_owned()),
        disabled_reason,
    }
}

/// 生成当前后端权威的新游戏初始化设置 Schema。
pub fn new_game_setup_schema() -> SetupSchema {
    new_game_setup_schema_for(&new_game_feature_support())
}

/// 按给定宿主功能声明生成初始化设置 Schema（便于单元测试覆盖不同宿主支持矩阵）。
pub fn new_game_setup_schema_for(features: &NewGameFeatureSupport) -> SetupSchema {
    let company_exempt_cond = SetupCondition::All {
        conditions: vec![
            eq_bool("company.enabled", true),
            eq_str("company.tax_mode", "Exempt"),
        ],
    };

    let basic_group = SetupGroup {
        id: "basic".to_owned(),
        title: "基础开局设置".to_owned(),
        description: None,
        collapsible: false,
        default_collapsed: false,
        presets: vec![],
        fields: vec![
            SetupField {
                id: "start_date".to_owned(),
                label: "模拟起始日期".to_owned(),
                hint: Some("合法范围 2000-01-01 至 2099-12-31；若落在休市日将保持原日，等待首个开市日。".to_owned()),
                widget: SetupFieldKind::Date {
                    min: Some("2000-01-01".to_owned()),
                    max: Some("2099-12-31".to_owned()),
                },
                default_value: Some(SetupFieldValue::String("2030-01-01".to_owned())),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "tick_granularity".to_owned(),
                label: "仿真时间粒度".to_owned(),
                hint: Some("1 秒/tick 为完整 A 股日内节奏；1 分钟/tick 为快节奏模式（每日 255 ticks），大幅加快多日推演。".to_owned()),
                widget: SetupFieldKind::Segmented {
                    options: vec![
                        opt("1s", "1 秒/tick（标准）"),
                        opt("10s", "10 秒/tick（快速）"),
                        opt("1m", "1 分钟/tick（极速）"),
                    ],
                },
                default_value: Some(SetupFieldValue::String("1s".to_owned())),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "player.starting_cash_yi".to_owned(),
                label: "玩家初始资金".to_owned(),
                hint: Some("可自定义开局可用现金（0.01 亿～100000 亿元，即 100 万元～10 万亿元）；默认 10000 亿元方便大单测试。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(0.01),
                    max: Some(100_000.0),
                    step: Some(100.0),
                    unit: Some("亿元".to_owned()),
                    placeholder: Some("10000".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(10_000.0)),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
        ],
    };

    let trading_fees_group = SetupGroup {
        id: "trading_fees".to_owned(),
        title: "交易税费".to_owned(),
        description: Some("A 股现行口径：双边佣金（默认万 2.5，最低 5 元）、卖出单向印花税（默认千 0.5）、双边过户费万 0.1。".to_owned()),
        collapsible: true,
        default_collapsed: true,
        presets: vec![
            SetupGroupPreset {
                id: "a-share-standard".to_owned(),
                label: "A 股现行标准".to_owned(),
                values: BTreeMap::from([
                    ("fees.commission_enabled".to_owned(), SetupFieldValue::Bool(true)),
                    ("fees.commission_rate_pct".to_owned(), SetupFieldValue::Number(0.025)),
                    ("fees.commission_min_mode".to_owned(), SetupFieldValue::String("standard".to_owned())),
                    ("fees.commission_min_yuan".to_owned(), SetupFieldValue::Number(5.0)),
                    ("fees.stamp_tax_enabled".to_owned(), SetupFieldValue::Bool(true)),
                    ("fees.stamp_tax_rate_pct".to_owned(), SetupFieldValue::Number(0.05)),
                ]),
            },
            SetupGroupPreset {
                id: "low-fee-no-min".to_owned(),
                label: "免五低佣".to_owned(),
                values: BTreeMap::from([
                    ("fees.commission_enabled".to_owned(), SetupFieldValue::Bool(true)),
                    ("fees.commission_rate_pct".to_owned(), SetupFieldValue::Number(0.01)),
                    ("fees.commission_min_mode".to_owned(), SetupFieldValue::String("none".to_owned())),
                    ("fees.commission_min_yuan".to_owned(), SetupFieldValue::Number(0.0)),
                    ("fees.stamp_tax_enabled".to_owned(), SetupFieldValue::Bool(true)),
                    ("fees.stamp_tax_rate_pct".to_owned(), SetupFieldValue::Number(0.05)),
                ]),
            },
            SetupGroupPreset {
                id: "zero-fees".to_owned(),
                label: "零税费（不抽血）".to_owned(),
                values: BTreeMap::from([
                    ("fees.commission_enabled".to_owned(), SetupFieldValue::Bool(false)),
                    ("fees.commission_rate_pct".to_owned(), SetupFieldValue::Number(0.0)),
                    ("fees.commission_min_mode".to_owned(), SetupFieldValue::String("none".to_owned())),
                    ("fees.commission_min_yuan".to_owned(), SetupFieldValue::Number(0.0)),
                    ("fees.stamp_tax_enabled".to_owned(), SetupFieldValue::Bool(false)),
                    ("fees.stamp_tax_rate_pct".to_owned(), SetupFieldValue::Number(0.0)),
                ]),
            },
        ],
        fields: vec![
            SetupField {
                id: "fees.commission_enabled".to_owned(),
                label: "收取交易佣金（双向）".to_owned(),
                hint: Some("关闭后佣金率与最低佣金均为 0。".to_owned()),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(true)),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "fees.commission_rate_pct".to_owned(),
                label: "交易佣金率".to_owned(),
                hint: Some("0.025% = 万分之 2.5，范围 0%–10%。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(0.0),
                    max: Some(MAX_RATE_PCT),
                    step: Some(0.005),
                    unit: Some("%".to_owned()),
                    placeholder: Some("0.025".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(0.025)),
                disabled_reason: None,
                visible_when: Some(eq_bool("fees.commission_enabled", true)),
                disabled_when: None,
            },
            SetupField {
                id: "fees.commission_min_mode".to_owned(),
                label: "最低佣金规则".to_owned(),
                hint: None,
                widget: SetupFieldKind::Segmented {
                    options: vec![
                        opt("standard", "标准 5 元"),
                        opt("none", "免五（0 元）"),
                        opt("custom", "自定义"),
                    ],
                },
                default_value: Some(SetupFieldValue::String("standard".to_owned())),
                disabled_reason: None,
                visible_when: Some(eq_bool("fees.commission_enabled", true)),
                disabled_when: None,
            },
            SetupField {
                id: "fees.commission_min_yuan".to_owned(),
                label: "自定义最低佣金".to_owned(),
                hint: Some("单位元，最多两位小数，范围 0–100000 元。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(0.0),
                    max: Some(100_000.0),
                    step: Some(0.5),
                    unit: Some("元".to_owned()),
                    placeholder: Some("5.00".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(5.0)),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_bool("fees.commission_enabled", true),
                        eq_str("fees.commission_min_mode", "custom"),
                    ],
                }),
                disabled_when: None,
            },
            SetupField {
                id: "fees.stamp_tax_enabled".to_owned(),
                label: "收取卖出印花税（仅卖出单向）".to_owned(),
                hint: Some("A 股现行标准为卖出千分之 0.5（0.05%）；ETF 卖出免征印花税。".to_owned()),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(true)),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "market.price_cage".to_owned(),
                label: "启用连续竞价 2% 价格笼子".to_owned(),
                hint: Some(
                    "开启后按现行 A 股规则限制连续竞价限价申报范围（基准价 ±2% 与 ±10 个最小价位取宽）；集合竞价与市价单不受笼子限制。关闭后连续竞价可直接按涨跌停价申报。"
                        .to_owned(),
                ),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(false)),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "market.intraday_u_curve".to_owned(),
                label: "启用日内 U 型活跃节律".to_owned(),
                hint: Some(
                    "开启后模拟真实 A 股 09:30–10:15 开盘活跃、午间平稳、14:25–15:00 尾盘活跃的交易到达节律；关闭后全天保持均匀到达率。"
                        .to_owned(),
                ),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(true)),
                disabled_reason: None,
                visible_when: None,
                disabled_when: Some(SetupConditionalReason {
                    condition: company_exempt_cond.clone(),
                    reason: "公司系统「不扣税」模式下印花税已锁定为 0%".to_owned(),
                }),
            },
            SetupField {
                id: "fees.stamp_tax_rate_pct".to_owned(),
                label: "卖出印花税率".to_owned(),
                hint: Some("0.05% = 千分之 0.5，范围 0%–10%。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(0.0),
                    max: Some(MAX_RATE_PCT),
                    step: Some(0.01),
                    unit: Some("%".to_owned()),
                    placeholder: Some("0.05".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(0.05)),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_bool("fees.stamp_tax_enabled", true),
                        SetupCondition::Any {
                            conditions: vec![
                                eq_bool("company.enabled", false),
                                neq_str("company.tax_mode", "Exempt"),
                            ],
                        },
                    ],
                }),
                disabled_when: None,
            },
        ],
    };

    let etf_group = SetupGroup {
        id: "etf_stabilization".to_owned(),
        title: "宽基 ETF 与平准基金（国家队）".to_owned(),
        description: Some("启用后将在市场中加入全市场宽基 ETF（510300），由 100% 实物托管库与 PCF 实物申赎支撑，可选开启国家队平准基金。".to_owned()),
        collapsible: false,
        default_collapsed: false,
        presets: vec![],
        fields: vec![
            SetupField {
                id: "etf.enabled".to_owned(),
                label: "启用全市场宽基 ETF（510300）与做市商".to_owned(),
                hint: Some("ETF 由 100% 实物托管库（PCF 篮子）支撑，实时计算参考净值 IOPV；做市商仅围绕 IOPV 双边做市并通过实物申赎再平衡，全市场资金与股权严格守恒，ETF 卖出免印花税。".to_owned()),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(false)),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "etf.stabilization_enabled".to_owned(),
                label: "启用平准基金（国家队）".to_owned(),
                hint: Some("国家队在市场急跌时托底买入 510300、急涨过热时逢高卖出抑制，采用迟滞退出与每日预算上限避免抖动。".to_owned()),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(false)),
                disabled_reason: None,
                visible_when: Some(eq_bool("etf.enabled", true)),
                disabled_when: None,
            },
            SetupField {
                id: "etf.stabilization_preset".to_owned(),
                label: "平准基金干预强度".to_owned(),
                hint: Some("温和：-3.5%/+4.0% 触发；标准：-2.5%/+3.0% 触发；强力：-1.5%/+2.0% 触发。".to_owned()),
                widget: SetupFieldKind::Segmented {
                    options: vec![
                        opt("Mild", "温和"),
                        opt("Standard", "标准"),
                        opt("Strong", "强力"),
                    ],
                },
                default_value: Some(SetupFieldValue::String("Standard".to_owned())),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_bool("etf.enabled", true),
                        eq_bool("etf.stabilization_enabled", true),
                    ],
                }),
                disabled_when: None,
            },
            SetupField {
                id: "etf.stabilization_inventory_policy".to_owned(),
                label: "高位仓位策略".to_owned(),
                hint: Some("逆周期持现不回补（推荐）：高位卖空后持现等待回调低吸，绝不高位接盘；高位企稳回补：仅在低波动温和回调时小步补回底仓。".to_owned()),
                widget: SetupFieldKind::Segmented {
                    options: vec![
                        opt("CounterCyclicalHoldCash", "逆周期持现不回补"),
                        opt("RebalanceToTarget", "高位企稳小步回补"),
                    ],
                },
                default_value: Some(SetupFieldValue::String("CounterCyclicalHoldCash".to_owned())),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_bool("etf.enabled", true),
                        eq_bool("etf.stabilization_enabled", true),
                    ],
                }),
                disabled_when: None,
            },
            SetupField {
                id: "etf.stabilization_funding_mode".to_owned(),
                label: "平准基金资金模式".to_owned(),
                hint: Some(
                    "自定义资金量用完即止；无限资金开局划拨 50 万亿元流动性池且不设单日买入总额上限（全市场现金仍严格守恒）。"
                        .to_owned(),
                ),
                widget: SetupFieldKind::Segmented {
                    options: vec![
                        opt("Finite", "自定义资金量"),
                        opt("Unlimited", "无限资金"),
                    ],
                },
                default_value: Some(SetupFieldValue::String("Finite".to_owned())),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_bool("etf.enabled", true),
                        eq_bool("etf.stabilization_enabled", true),
                    ],
                }),
                disabled_when: None,
            },
            SetupField {
                id: "etf.stabilization_initial_cash_yi".to_owned(),
                label: "平准基金初始资金量".to_owned(),
                hint: Some("默认 100 亿元，可配置 10–100000 亿元。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(10.0),
                    max: Some(100_000.0),
                    step: Some(10.0),
                    unit: Some("亿元".to_owned()),
                    placeholder: Some("100".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(100.0)),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_bool("etf.enabled", true),
                        eq_bool("etf.stabilization_enabled", true),
                        eq_str("etf.stabilization_funding_mode", "Finite"),
                    ],
                }),
                disabled_when: None,
            },
        ],
    };

    let float_group = SetupGroup {
        id: "float_allocation".to_owned(),
        title: "初始持仓分配".to_owned(),
        description: Some(
            "类别权重按总和归一；等比例分配时余股按账户顺序分配，缺少的类别会重新归一。".to_owned(),
        ),
        collapsible: true,
        default_collapsed: true,
        presets: vec![],
        fields: vec![
            SetupField {
                id: "float.between_kinds".to_owned(),
                label: "类别间分配方式".to_owned(),
                hint: None,
                widget: SetupFieldKind::Segmented {
                    options: vec![opt("Random", "随机分配"), opt("Percentage", "按类别比例")],
                },
                default_value: Some(SetupFieldValue::String("Percentage".to_owned())),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "float.retail_pct".to_owned(),
                label: "散户类别占比".to_owned(),
                hint: None,
                widget: SetupFieldKind::Number {
                    min: Some(0.0),
                    max: Some(100.0),
                    step: Some(0.1),
                    unit: Some("%".to_owned()),
                    placeholder: Some("45".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(45.0)),
                disabled_reason: None,
                visible_when: Some(eq_str("float.between_kinds", "Percentage")),
                disabled_when: None,
            },
            SetupField {
                id: "float.inst_pct".to_owned(),
                label: "机构类别占比".to_owned(),
                hint: None,
                widget: SetupFieldKind::Number {
                    min: Some(0.0),
                    max: Some(100.0),
                    step: Some(0.1),
                    unit: Some("%".to_owned()),
                    placeholder: Some("53".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(53.0)),
                disabled_reason: None,
                visible_when: Some(eq_str("float.between_kinds", "Percentage")),
                disabled_when: None,
            },
            SetupField {
                id: "float.hot_pct".to_owned(),
                label: "游资类别占比".to_owned(),
                hint: None,
                widget: SetupFieldKind::Number {
                    min: Some(0.0),
                    max: Some(100.0),
                    step: Some(0.1),
                    unit: Some("%".to_owned()),
                    placeholder: Some("2".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(2.0)),
                disabled_reason: None,
                visible_when: Some(eq_str("float.between_kinds", "Percentage")),
                disabled_when: None,
            },
            SetupField {
                id: "float.within_kind".to_owned(),
                label: "类别内分配方式".to_owned(),
                hint: None,
                widget: SetupFieldKind::Segmented {
                    options: vec![
                        opt("EqualPercentage", "等比例分配"),
                        opt("Random", "随机分配"),
                    ],
                },
                default_value: Some(SetupFieldValue::String("Random".to_owned())),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
        ],
    };

    let advanced_group = SetupGroup {
        id: "advanced".to_owned(),
        title: "高级设置（财报与公司系统）".to_owned(),
        description: Some("默认按季度财报且关闭公司系统创建；展开后可开启月度财报或上市公司基本面模拟。".to_owned()),
        collapsible: true,
        default_collapsed: true,
        presets: vec![],
        fields: vec![
            SetupField {
                id: "report.frequency".to_owned(),
                label: "财报披露频率".to_owned(),
                hint: None,
                widget: SetupFieldKind::Radio {
                    options: vec![
                        opt_hint("Quarterly", "季度财报（默认）", "沿用 A 股自然季报/半年报/年报披露节奏。", None),
                        opt_hint(
                            "Monthly",
                            "月度财报",
                            "按月披露经营快报；需明确选择次月排期。",
                            feature_disabled_reason(&features.monthly_reports),
                        ),
                    ],
                },
                default_value: Some(SetupFieldValue::String("Quarterly".to_owned())),
                disabled_reason: None,
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "report.monthly_schedule".to_owned(),
                label: "月报披露排期".to_owned(),
                hint: Some("选择月度财报时必须明确指定排期。".to_owned()),
                widget: SetupFieldKind::Select {
                    options: vec![
                        opt("", "请选择月报排期"),
                        opt("FirstDayEvening", "次月 1 日 18:00"),
                        opt("TenthDayEvening", "次月 10 日 18:00"),
                        opt("Custom", "自定义次月日期与时刻"),
                    ],
                },
                default_value: Some(SetupFieldValue::String(String::new())),
                disabled_reason: None,
                visible_when: Some(eq_str("report.frequency", "Monthly")),
                disabled_when: None,
            },
            SetupField {
                id: "report.monthly_custom_day".to_owned(),
                label: "自定义月报日期（次月）".to_owned(),
                hint: Some("1–28 日整数，不自动截断。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(1.0),
                    max: Some(28.0),
                    step: Some(1.0),
                    unit: Some("日".to_owned()),
                    placeholder: Some("5".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(5.0)),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_str("report.frequency", "Monthly"),
                        eq_str("report.monthly_schedule", "Custom"),
                    ],
                }),
                disabled_when: None,
            },
            SetupField {
                id: "report.monthly_custom_time".to_owned(),
                label: "自定义月报时刻".to_owned(),
                hint: Some("24 小时制 HH:MM 或 HH:MM:SS（00:00:00–23:59:59）。".to_owned()),
                widget: SetupFieldKind::Text {
                    placeholder: Some("18:00:00".to_owned()),
                    max_length: Some(8),
                },
                default_value: Some(SetupFieldValue::String("18:00:00".to_owned())),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_str("report.frequency", "Monthly"),
                        eq_str("report.monthly_schedule", "Custom"),
                    ],
                }),
                disabled_when: None,
            },
            SetupField {
                id: "report.monthly_delay_days".to_owned(),
                label: "月报随机延迟上限".to_owned(),
                hint: Some("0 表示不延迟；1–31 表示每家公司按 seed 在 0..=N 日内均匀随机延迟。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(0.0),
                    max: Some(31.0),
                    step: Some(1.0),
                    unit: Some("日".to_owned()),
                    placeholder: Some("0".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(0.0)),
                disabled_reason: None,
                visible_when: Some(eq_str("report.frequency", "Monthly")),
                disabled_when: None,
            },
            SetupField {
                id: "company.enabled".to_owned(),
                label: format!("启用公司系统（Simple，默认预设 {DEFAULT_COMPANY_PRESET_ID}）"),
                hint: Some("开启后各上市公司按季度生成虚拟营收、开支与利润，并装配股东名册与注册资本。参数为游戏虚拟值，不对应真实公司，也不由股价倒推；默认不配置分红/送转偏好，不承诺分红。".to_owned()),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(false)),
                disabled_reason: feature_disabled_reason(&features.company_system_simple),
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "company.simulation_mode".to_owned(),
                label: "公司系统 Simulation 模式".to_owned(),
                hint: None,
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(false)),
                disabled_reason: feature_disabled_reason(&features.company_system_simulation)
                    .or_else(|| Some("公司系统 Simulation 模式尚未实现".to_owned())),
                visible_when: None,
                disabled_when: None,
            },
            SetupField {
                id: "company.tax_mode".to_owned(),
                label: "现金分红税务模式".to_owned(),
                hint: None,
                widget: SetupFieldKind::Radio {
                    options: vec![
                        opt_hint(
                            "FlatWithholding",
                            "简税（固定比例预扣）",
                            "按固定比例统一预扣现金分红税，默认 1000 bp（10%）。",
                            feature_disabled_reason(&features.dividend_tax_flat_withholding),
                        ),
                        opt_hint(
                            "AShareIndividual",
                            "大 A 方式（按持股期限分档）",
                            "持股 1 个月以内 20%，1 个月至 1 年 10%，超过 1 年免征（现行 A 股个人股息红利差别化政策）。",
                            feature_disabled_reason(&features.dividend_tax_ashare_individual),
                        ),
                        opt_hint(
                            "Exempt",
                            "不扣税（免征分红税与印花税）",
                            "同时将本局卖出印花税率锁定为 0%。",
                            feature_disabled_reason(&features.dividend_tax_exempt),
                        ),
                    ],
                },
                default_value: Some(SetupFieldValue::String("FlatWithholding".to_owned())),
                disabled_reason: None,
                visible_when: Some(eq_bool("company.enabled", true)),
                disabled_when: None,
            },
            SetupField {
                id: "company.flat_withholding_bp".to_owned(),
                label: "简税预扣比例".to_owned(),
                hint: Some("基点（bp），1000 bp = 10%，合法范围 0–10000 bp。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(0.0),
                    max: Some(10_000.0),
                    step: Some(100.0),
                    unit: Some("bp".to_owned()),
                    placeholder: Some("1000".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(1000.0)),
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_bool("company.enabled", true),
                        eq_str("company.tax_mode", "FlatWithholding"),
                    ],
                }),
                disabled_when: None,
            },
            SetupField {
                id: "company.ashare_tax_notice".to_owned(),
                label: "大 A 股息税建账耗时提示".to_owned(),
                hint: None,
                widget: SetupFieldKind::Notice {
                    tone: SetupNoticeTone::Warning,
                    text: "大 A 方式需为每个个人账户开立股息税账：按默认 2 万散户规模，创建新局可能需要数分钟（2026-12-15 引擎实测：2000 散户约 0.6 秒、4000 散户约 2.1 秒，耗时随规模约平方增长）。".to_owned(),
                },
                default_value: None,
                disabled_reason: None,
                visible_when: Some(SetupCondition::All {
                    conditions: vec![
                        eq_bool("company.enabled", true),
                        eq_str("company.tax_mode", "AShareIndividual"),
                    ],
                }),
                disabled_when: None,
            },
            SetupField {
                id: "company.rights_offering_enabled".to_owned(),
                label: "配股／增发".to_owned(),
                hint: Some("ADR-0039：仅新游戏生效，随存档固化。".to_owned()),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(false)),
                disabled_reason: feature_disabled_reason(&features.rights_offering),
                visible_when: Some(eq_bool("company.enabled", true)),
                disabled_when: None,
            },
            SetupField {
                id: "company.issuer_repurchase_enabled".to_owned(),
                label: "发行人回购".to_owned(),
                hint: Some("ADR-0038：开启时开局为发行人开立回购专户（零现金起步）。".to_owned()),
                widget: SetupFieldKind::Toggle,
                default_value: Some(SetupFieldValue::Bool(false)),
                disabled_reason: feature_disabled_reason(&features.issuer_repurchase),
                visible_when: Some(eq_bool("company.enabled", true)),
                disabled_when: None,
            },
            SetupField {
                id: "company.par_value_yuan".to_owned(),
                label: "每股面值".to_owned(),
                hint: Some("默认 1.00 元（A 股普通股法定面值口径），单位元，最多两位小数。".to_owned()),
                widget: SetupFieldKind::Number {
                    min: Some(0.01),
                    max: Some(1000.0),
                    step: Some(0.01),
                    unit: Some("元".to_owned()),
                    placeholder: Some("1.00".to_owned()),
                },
                default_value: Some(SetupFieldValue::Number(1.0)),
                disabled_reason: None,
                visible_when: Some(eq_bool("company.enabled", true)),
                disabled_when: None,
            },
            SetupField {
                id: "company.preset_table".to_owned(),
                label: "默认公司预设（每季度基准）".to_owned(),
                hint: None,
                widget: SetupFieldKind::InfoTable {
                    columns: vec![
                        "证券".to_owned(),
                        "营收（亿元）".to_owned(),
                        "固定开支（亿元）".to_owned(),
                        "变动开支占比".to_owned(),
                    ],
                    rows: vec![
                        vec!["稳健实业 600101".to_owned(), "60.0".to_owned(), "15.0".to_owned(), "65%".to_owned()],
                        vec!["芯片科技 002156".to_owned(), "30.0".to_owned(), "9.0".to_owned(), "55%".to_owned()],
                        vec!["短线题材 300260".to_owned(), "8.0".to_owned(), "2.5".to_owned(), "50%".to_owned()],
                        vec!["人气妖股 600610".to_owned(), "5.0".to_owned(), "1.8".to_owned(), "60%".to_owned()],
                        vec!["ST低价股 000812".to_owned(), "3.0".to_owned(), "1.6".to_owned(), "55%".to_owned()],
                    ],
                },
                default_value: None,
                disabled_reason: None,
                visible_when: Some(eq_bool("company.enabled", true)),
                disabled_when: None,
            },
            SetupField {
                id: "company.accounting_notice".to_owned(),
                label: "会计口径说明".to_owned(),
                hint: None,
                widget: SetupFieldKind::Notice {
                    tone: SetupNoticeTone::Info,
                    text: "会计口径：增值税 13%、企业所得税 25%、亏损结转 5 年；自然季度结算，8 个季度虚拟前史；期间波动由本局 seed 的有界扰动产生。".to_owned(),
                },
                default_value: None,
                disabled_reason: None,
                visible_when: Some(eq_bool("company.enabled", true)),
                disabled_when: None,
            },
        ],
    };

    SetupSchema {
        schema_version: SETUP_SCHEMA_VERSION,
        title: "新游戏设置".to_owned(),
        description: "以下选项由后端统一声明，开局时写入新局设置并随存档固化，进入游戏后不可修改。"
            .to_owned(),
        groups: vec![
            basic_group,
            trading_fees_group,
            etf_group,
            float_group,
            advanced_group,
        ],
    }
}

/// 从 Schema 提取所有带默认值的字段初值映射。
pub fn default_setup_values(schema: &SetupSchema) -> BTreeMap<String, SetupFieldValue> {
    let mut values = BTreeMap::new();
    for group in &schema.groups {
        for field in &group.fields {
            if let Some(default_value) = &field.default_value {
                values.insert(field.id.clone(), default_value.clone());
            }
        }
    }
    values
}

fn known_editable_field_ids(schema: &SetupSchema) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for group in &schema.groups {
        for field in &group.fields {
            if !matches!(
                field.widget,
                SetupFieldKind::Notice { .. } | SetupFieldKind::InfoTable { .. }
            ) {
                ids.insert(field.id.clone());
            }
        }
    }
    ids
}

fn get_bool(
    values: &BTreeMap<String, SetupFieldValue>,
    defaults: &BTreeMap<String, SetupFieldValue>,
    field_id: &str,
) -> Result<bool, SetupValidationError> {
    match values.get(field_id).or_else(|| defaults.get(field_id)) {
        Some(SetupFieldValue::Bool(v)) => Ok(*v),
        Some(_) => Err(SetupValidationError::single(
            field_id,
            format!("字段 {field_id} 必须为布尔值"),
        )),
        None => Err(SetupValidationError::single(
            field_id,
            format!("缺少必填字段 {field_id}"),
        )),
    }
}

fn get_string<'a>(
    values: &'a BTreeMap<String, SetupFieldValue>,
    defaults: &'a BTreeMap<String, SetupFieldValue>,
    field_id: &str,
) -> Result<&'a str, SetupValidationError> {
    match values.get(field_id).or_else(|| defaults.get(field_id)) {
        Some(SetupFieldValue::String(v)) => Ok(v.as_str()),
        Some(_) => Err(SetupValidationError::single(
            field_id,
            format!("字段 {field_id} 必须为字符串"),
        )),
        None => Err(SetupValidationError::single(
            field_id,
            format!("缺少必填字段 {field_id}"),
        )),
    }
}

fn get_number(
    values: &BTreeMap<String, SetupFieldValue>,
    defaults: &BTreeMap<String, SetupFieldValue>,
    field_id: &str,
) -> Result<f64, SetupValidationError> {
    match values.get(field_id).or_else(|| defaults.get(field_id)) {
        Some(SetupFieldValue::Number(v)) if v.is_finite() => Ok(*v),
        Some(SetupFieldValue::Number(_)) => Err(SetupValidationError::single(
            field_id,
            format!("字段 {field_id} 必须为有限数值"),
        )),
        Some(_) => Err(SetupValidationError::single(
            field_id,
            format!("字段 {field_id} 必须为数值"),
        )),
        None => Err(SetupValidationError::single(
            field_id,
            format!("缺少必填字段 {field_id}"),
        )),
    }
}

fn require_supported(
    support: &FeatureSupport,
    field_id: &str,
    label: &str,
) -> Result<(), SetupValidationError> {
    if let FeatureSupport::Unsupported { reason } = support {
        return Err(SetupValidationError::single(
            field_id,
            format!("当前宿主不支持{label}：{reason}"),
        ));
    }
    Ok(())
}

fn parse_civil_date_field(raw: &str) -> Result<CivilDate, SetupValidationError> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return Err(SetupValidationError::single(
            "start_date",
            "模拟起始日期不是有效公历日（格式 YYYY-MM-DD）",
        ));
    }
    let year: i32 = parts[0]
        .parse()
        .map_err(|_| SetupValidationError::single("start_date", "模拟起始日期年份无效"))?;
    let month: u8 = parts[1]
        .parse()
        .map_err(|_| SetupValidationError::single("start_date", "模拟起始日期月份无效"))?;
    let day: u8 = parts[2]
        .parse()
        .map_err(|_| SetupValidationError::single("start_date", "模拟起始日期日无效"))?;
    let date = CivilDate::from_ymd(year, month, day)
        .map_err(|_| SetupValidationError::single("start_date", "模拟起始日期不是有效公历日"))?;
    if !(2000..=2099).contains(&year) {
        return Err(SetupValidationError::single(
            "start_date",
            "模拟起始日期必须在 2000-01-01 至 2099-12-31 之间",
        ));
    }
    Ok(date)
}

fn parse_yuan_to_cents(
    yuan: f64,
    field_id: &str,
    label: &str,
    min_cents: i64,
    max_cents: i64,
) -> Result<Money, SetupValidationError> {
    if !yuan.is_finite() || yuan < 0.0 {
        return Err(SetupValidationError::single(
            field_id,
            format!("{label}必须为非负数值"),
        ));
    }
    let scaled = yuan * 100.0;
    let rounded = scaled.round();
    if (scaled - rounded).abs() > 1e-6 {
        return Err(SetupValidationError::single(
            field_id,
            format!("{label}最多支持两位小数"),
        ));
    }
    let cents = rounded as i64;
    if cents < min_cents || cents > max_cents {
        return Err(SetupValidationError::single(
            field_id,
            format!(
                "{label}超出合法范围（{:.2}–{:.2} 元）",
                min_cents as f64 / 100.0,
                max_cents as f64 / 100.0
            ),
        ));
    }
    Ok(Money::from_cents(cents))
}

fn parse_hms_seconds(raw: &str, field_id: &str) -> Result<u32, SetupValidationError> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split(':').collect();
    if !(parts.len() == 2 || parts.len() == 3) {
        return Err(SetupValidationError::single(
            field_id,
            "月报时间必须为 HH:MM 或 HH:MM:SS（00:00:00–23:59:59）",
        ));
    }
    if parts
        .iter()
        .any(|part| part.len() != 2 || !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(SetupValidationError::single(
            field_id,
            "月报时间必须为两位数字组成的 HH:MM 或 HH:MM:SS",
        ));
    }
    let hour: u32 = parts[0]
        .parse()
        .map_err(|_| SetupValidationError::single(field_id, "月报时间小时无效"))?;
    let minute: u32 = parts[1]
        .parse()
        .map_err(|_| SetupValidationError::single(field_id, "月报时间分钟无效"))?;
    let second: u32 = if parts.len() == 3 {
        parts[2]
            .parse()
            .map_err(|_| SetupValidationError::single(field_id, "月报时间秒数无效"))?
    } else {
        0
    };
    if hour > 23 || minute > 59 || second > 59 {
        return Err(SetupValidationError::single(
            field_id,
            "月报时间必须为 00:00:00–23:59:59，不自动截断",
        ));
    }
    Ok(hour * 3600 + minute * 60 + second)
}

fn build_default_broad_etf_spec() -> StockSpec {
    StockSpec {
        code: StockCode(DEFAULT_BROAD_ETF_CODE.to_owned()),
        exchange: StockExchange::Shanghai,
        initial_price: Money::from_cents(400),
        category: SecurityCategory::BroadMarketEtf,
        limit_pct: 0.10,
        tick: Money::from_cents(1),
        total_shares: 5_000_000_000,
        float_shares: 2_000_000_000,
    }
}

fn compute_constituent_weights_bp(
    stocks: &[StockSpec],
) -> Result<Vec<EtfConstituentWeight>, SetupValidationError> {
    let constituents: Vec<&StockSpec> = stocks
        .iter()
        .filter(|s| s.category != SecurityCategory::BroadMarketEtf)
        .collect();
    if constituents.is_empty() {
        return Err(SetupValidationError::single(
            "etf.enabled",
            "启用宽基 ETF 时股票池至少需要一只非 ETF 成份股",
        ));
    }
    let caps: Vec<u128> = constituents
        .iter()
        .map(|s| {
            let price = u128::try_from(s.initial_price.cents()).unwrap_or(0);
            let shares = u128::from(s.float_shares.max(1));
            if price > 0 {
                price * shares
            } else {
                1
            }
        })
        .collect();
    let total_cap: u128 = caps.iter().sum::<u128>().max(1);
    let mut remaining: u32 = 10_000;
    let mut weights = Vec::with_capacity(constituents.len());
    for (index, stock) in constituents.iter().enumerate() {
        if index + 1 == constituents.len() {
            weights.push(EtfConstituentWeight {
                code: stock.code.clone(),
                weight_bp: remaining,
            });
        } else {
            let raw = ((caps[index] * 10_000) / total_cap) as u32;
            let max_allowed = remaining.saturating_sub((constituents.len() - 1 - index) as u32);
            let weight = raw.max(1).min(max_allowed);
            remaining -= weight;
            weights.push(EtfConstituentWeight {
                code: stock.code.clone(),
                weight_bp: weight,
            });
        }
    }
    Ok(weights)
}

fn build_stabilization_config(
    etf_code: StockCode,
    preset: StabilizationPreset,
    inventory_policy: StabilizationInventoryPolicy,
    initial_cash: Money,
    unlimited_cash: bool,
) -> StabilizationFundConfig {
    let initial_shares = 100_000_000; // 1 亿份初始 ETF 底仓
    let target_shares = initial_shares;
    match preset {
        StabilizationPreset::Mild => StabilizationFundConfig {
            target_code: etf_code,
            initial_cash,
            initial_shares,
            preset,
            inventory_policy,
            target_shares,
            intraday_drop_trigger_bp: -350,
            anchor_drop_trigger_bp: -800,
            intraday_surge_trigger_bp: 400,
            anchor_surge_trigger_bp: 1000,
            hysteresis_exit_bp: 100,
            max_daily_budget_bp: 1500,
            protect_cost_on_sell: true,
            unlimited_cash,
        },
        StabilizationPreset::Strong => StabilizationFundConfig {
            target_code: etf_code,
            initial_cash,
            initial_shares,
            preset,
            inventory_policy,
            target_shares,
            intraday_drop_trigger_bp: -150,
            anchor_drop_trigger_bp: -400,
            intraday_surge_trigger_bp: 200,
            anchor_surge_trigger_bp: 600,
            hysteresis_exit_bp: 60,
            max_daily_budget_bp: 4000,
            protect_cost_on_sell: true,
            unlimited_cash,
        },
        StabilizationPreset::Standard | StabilizationPreset::Custom => StabilizationFundConfig {
            target_code: etf_code,
            initial_cash,
            initial_shares,
            preset: StabilizationPreset::Standard,
            inventory_policy,
            target_shares,
            intraday_drop_trigger_bp: -250,
            anchor_drop_trigger_bp: -600,
            intraday_surge_trigger_bp: 300,
            anchor_surge_trigger_bp: 800,
            hysteresis_exit_bp: 80,
            max_daily_budget_bp: 2500,
            protect_cost_on_sell: true,
            unlimited_cash,
        },
    }
}

struct DefaultCompanyProfile {
    revenue_cents: i128,
    fixed_expense_cents: i128,
    variable_ratio_bp: i32,
    revenue_trend: AnnualTrendConfig,
    revenue_noise: PeriodNoiseConfig,
    demand_sensitivity_bp: i32,
}

fn noise(monthly: i32, quarterly: i32, half_year: i32, annual: i32) -> PeriodNoiseConfig {
    PeriodNoiseConfig {
        monthly_bp: monthly,
        quarterly_bp: quarterly,
        half_year_bp: half_year,
        annual_bp: annual,
    }
}

fn default_company_profile(code: &str) -> Option<DefaultCompanyProfile> {
    match code {
        "600101" => Some(DefaultCompanyProfile {
            revenue_cents: 600_000_000_000,
            fixed_expense_cents: 150_000_000_000,
            variable_ratio_bp: 6500,
            revenue_trend: AnnualTrendConfig::Fixed {
                annual_growth_bp: 500,
            },
            revenue_noise: noise(200, 300, 400, 500),
            demand_sensitivity_bp: 3000,
        }),
        "002156" => Some(DefaultCompanyProfile {
            revenue_cents: 300_000_000_000,
            fixed_expense_cents: 90_000_000_000,
            variable_ratio_bp: 5500,
            revenue_trend: AnnualTrendConfig::Persistent {
                annual_growth_min_bp: 800,
                annual_growth_max_bp: 2500,
                duration_min_months: 6,
                duration_max_months: 18,
            },
            revenue_noise: noise(600, 800, 1000, 1200),
            demand_sensitivity_bp: 8000,
        }),
        "300260" => Some(DefaultCompanyProfile {
            revenue_cents: 80_000_000_000,
            fixed_expense_cents: 25_000_000_000,
            variable_ratio_bp: 5000,
            revenue_trend: AnnualTrendConfig::Persistent {
                annual_growth_min_bp: 1000,
                annual_growth_max_bp: 3000,
                duration_min_months: 6,
                duration_max_months: 18,
            },
            revenue_noise: noise(800, 1000, 1200, 1500),
            demand_sensitivity_bp: 6000,
        }),
        "600610" => Some(DefaultCompanyProfile {
            revenue_cents: 50_000_000_000,
            fixed_expense_cents: 18_000_000_000,
            variable_ratio_bp: 6000,
            revenue_trend: AnnualTrendConfig::Persistent {
                annual_growth_min_bp: -1000,
                annual_growth_max_bp: 2000,
                duration_min_months: 3,
                duration_max_months: 12,
            },
            revenue_noise: noise(1200, 1500, 1800, 2000),
            demand_sensitivity_bp: 7000,
        }),
        "000812" => Some(DefaultCompanyProfile {
            revenue_cents: 30_000_000_000,
            fixed_expense_cents: 16_000_000_000,
            variable_ratio_bp: 5500,
            revenue_trend: AnnualTrendConfig::Fixed {
                annual_growth_bp: -300,
            },
            revenue_noise: noise(800, 1000, 1200, 1500),
            demand_sensitivity_bp: 5000,
        }),
        _ => None,
    }
}

fn build_default_company_system_config(
    stocks: &[StockSpec],
    par_value: Money,
) -> Result<CompanySystemConfig, SetupValidationError> {
    let mut non_etf: Vec<&StockSpec> = stocks
        .iter()
        .filter(|s| s.category != SecurityCategory::BroadMarketEtf)
        .collect();
    non_etf.sort_by(|a, b| a.code.0.cmp(&b.code.0));
    let mut companies = Vec::with_capacity(non_etf.len());
    for (idx, stock) in non_etf.iter().enumerate() {
        let profile = default_company_profile(stock.code.0.as_str()).ok_or_else(|| {
            SetupValidationError::single(
                "company.enabled",
                format!(
                    "默认公司预设没有 {} 的参数；请为该证券显式配置公司系统",
                    stock.code.0
                ),
            )
        })?;
        let capital_cents = i128::from(par_value.cents()) * i128::from(stock.total_shares);
        let capital = AccountingAmount::from_cents(capital_cents);
        companies.push(SimpleCompanyConfig {
            company: CompanyId(idx as u32),
            kind: CompanyKind::Industrial,
            generation: PeriodGenerationParameters {
                initial_revenue: AccountingAmount::from_cents(profile.revenue_cents),
                initial_fixed_expense: AccountingAmount::from_cents(profile.fixed_expense_cents),
                revenue_trend: profile.revenue_trend,
                fixed_expense_trend: AnnualTrendConfig::Fixed {
                    annual_growth_bp: 300,
                },
                revenue_noise: profile.revenue_noise,
                fixed_expense_noise: noise(100, 150, 200, 300),
                demand_sensitivity_bp: profile.demand_sensitivity_bp,
                variable_expense: PeriodVariableExpenseRule::RevenueRatio {
                    ratio_bp: profile.variable_ratio_bp,
                    noise: noise(100, 150, 200, 300),
                },
            },
            finance: SimpleFinanceConfig {
                opening_lines: vec![
                    JournalLine {
                        account: LedgerAccountId("1122".to_owned()),
                        side: PostingSide::Debit,
                        amount: capital,
                    },
                    JournalLine {
                        account: LedgerAccountId("4001".to_owned()),
                        side: PostingSide::Credit,
                        amount: capital,
                    },
                ],
                tax_policy: TaxPolicy {
                    version: 1,
                    vat: VatPolicy {
                        output_rate_bp: 1300,
                        input_rate_bp: 1300,
                        deductible_share_bp: 10_000,
                    },
                    income_tax: IncomeTaxPolicy {
                        rate_bp: 2500,
                        loss_carryforward_years: 5,
                    },
                },
                summary_rule: SimpleSummaryRule::ReceivableRevenuePayableExpenses,
                book_display: SimpleBookDisplayConfig {
                    investment_of_revenue_bp: 3000,
                },
            },
            preferences: SimpleCompanyPreferences {
                cash_dividend: None,
                stock_distribution: None,
            },
        });
    }

    Ok(CompanySystemConfig::Simple(SimpleConfig {
        environment: SimpleEnvironmentConfig {
            initial_change_bp: 200,
            persistence_bp: 8000,
            noise: noise(100, 150, 200, 300),
        },
        companies,
        prehistory_periods: 8,
        settlement_cycle: SettlementCycle::Quarterly,
    }))
}

/// 将前端提交的通用表单值严格校验并应用到 `base_setup`，生成可直接开局的 `SessionSetup`。
pub fn resolve_new_game_setup(
    base_setup: SessionSetup,
    values: &BTreeMap<String, SetupFieldValue>,
) -> Result<SessionSetup, SetupValidationError> {
    resolve_new_game_setup_for(base_setup, values, &new_game_feature_support())
}

/// 按给定宿主功能声明解析新游戏设置（便于单元测试覆盖不支持功能的显式拒绝）。
pub fn resolve_new_game_setup_for(
    mut setup: SessionSetup,
    values: &BTreeMap<String, SetupFieldValue>,
    features: &NewGameFeatureSupport,
) -> Result<SessionSetup, SetupValidationError> {
    let schema = new_game_setup_schema_for(features);
    let defaults = default_setup_values(&schema);
    let known_ids = known_editable_field_ids(&schema);

    for key in values.keys() {
        if !known_ids.contains(key) {
            return Err(SetupValidationError::single(
                key.clone(),
                format!("未知的初始化设置字段：{key}"),
            ));
        }
    }

    // 1. 基础开局设置：起始日期 & 仿真时间粒度
    let start_date_str = get_string(values, &defaults, "start_date")?;
    setup.start_date = parse_civil_date_field(start_date_str)?;

    let tick_granularity = get_string(values, &defaults, "tick_granularity")?;
    match tick_granularity {
        "1s" => {
            setup.ticks_per_day = 15_300;
            setup.auction_ticks = 900;
            setup.closing_auction_ticks = 180;
        }
        "10s" => {
            setup.ticks_per_day = 1_530;
            setup.auction_ticks = 90;
            setup.closing_auction_ticks = 18;
        }
        "1m" => {
            setup.ticks_per_day = 255;
            setup.auction_ticks = 15;
            setup.closing_auction_ticks = 3;
        }
        other => {
            return Err(SetupValidationError::single(
                "tick_granularity",
                format!("未知仿真时间粒度：{other}"),
            ));
        }
    }

    let player_cash_yi = get_number(values, &defaults, "player.starting_cash_yi")?;
    if !player_cash_yi.is_finite() || !(0.01..=100_000.0).contains(&player_cash_yi) {
        return Err(SetupValidationError::single(
            "player.starting_cash_yi",
            "玩家初始资金必须在 0.01 亿元至 100000 亿元之间",
        ));
    }
    setup.config.starting_cash = Money::from_cents((player_cash_yi * 10_000_000_000.0).round() as i64);

    setup.config.price_cage_enabled = get_bool(values, &defaults, "market.price_cage")?;
    setup.config.intraday_u_curve_enabled = get_bool(values, &defaults, "market.intraday_u_curve")?;

    // 2. 初始持仓分配
    let between_kinds = get_string(values, &defaults, "float.between_kinds")?;
    let within_kind = match get_string(values, &defaults, "float.within_kind")? {
        "EqualPercentage" => WithinKindDistribution::EqualPercentage,
        "Random" => WithinKindDistribution::Random,
        other => {
            return Err(SetupValidationError::single(
                "float.within_kind",
                format!("未知类别内分配方式：{other}"),
            ));
        }
    };
    setup.float_allocation = match between_kinds {
        "Random" => FloatAllocation {
            between_kinds: BetweenKindDistribution::Random,
            within_kind,
        },
        "Percentage" => {
            let retail_pct = get_number(values, &defaults, "float.retail_pct")?;
            let inst_pct = get_number(values, &defaults, "float.inst_pct")?;
            let hot_pct = get_number(values, &defaults, "float.hot_pct")?;
            for (field_id, pct) in [
                ("float.retail_pct", retail_pct),
                ("float.inst_pct", inst_pct),
                ("float.hot_pct", hot_pct),
            ] {
                if pct < 0.0 {
                    return Err(SetupValidationError::single(
                        field_id,
                        "类别占比百分比不能为负",
                    ));
                }
            }
            if retail_pct + inst_pct + hot_pct <= 0.0 {
                return Err(SetupValidationError::single(
                    "float.retail_pct",
                    "散户、机构、游资类别占比之和必须大于 0",
                ));
            }
            FloatAllocation {
                between_kinds: BetweenKindDistribution::Percentage {
                    retail: retail_pct / 100.0,
                    inst: inst_pct / 100.0,
                    hot: hot_pct / 100.0,
                },
                within_kind,
            }
        }
        other => {
            return Err(SetupValidationError::single(
                "float.between_kinds",
                format!("未知类别间分配方式：{other}"),
            ));
        }
    };

    // 3. 财报披露频率
    let report_freq = get_string(values, &defaults, "report.frequency")?;
    setup.report_frequency = match report_freq {
        "Quarterly" => None,
        "Monthly" => {
            require_supported(&features.monthly_reports, "report.frequency", "月度财报")?;
            let schedule_kind = get_string(values, &defaults, "report.monthly_schedule")?;
            let delay_days_num = get_number(values, &defaults, "report.monthly_delay_days")?;
            if delay_days_num < 0.0
                || delay_days_num > 31.0
                || (delay_days_num - delay_days_num.round()).abs() > 1e-6
            {
                return Err(SetupValidationError::single(
                    "report.monthly_delay_days",
                    "月报随机延迟上限必须为 0–31 的整数",
                ));
            }
            let delay_days = delay_days_num.round() as u8;
            let delay = if delay_days == 0 {
                MonthlyReportDelay::None
            } else {
                MonthlyReportDelay::Uniform {
                    max_days: delay_days,
                }
            };
            let schedule = match schedule_kind {
                "" => {
                    return Err(SetupValidationError::single(
                        "report.monthly_schedule",
                        "请明确选择月报排期后再创建新局",
                    ));
                }
                "FirstDayEvening" => MonthlyReportSchedule::Preset {
                    preset: MonthlyReportPreset::FirstDayEvening,
                    delay,
                },
                "TenthDayEvening" => MonthlyReportSchedule::Preset {
                    preset: MonthlyReportPreset::TenthDayEvening,
                    delay,
                },
                "Custom" => {
                    let day_num = get_number(values, &defaults, "report.monthly_custom_day")?;
                    if !(1.0..=28.0).contains(&day_num) || (day_num - day_num.round()).abs() > 1e-6
                    {
                        return Err(SetupValidationError::single(
                            "report.monthly_custom_day",
                            "月报日期必须为次月 1–28 日整数，不自动截断",
                        ));
                    }
                    let time_str = get_string(values, &defaults, "report.monthly_custom_time")?;
                    let second_of_day = parse_hms_seconds(time_str, "report.monthly_custom_time")?;
                    MonthlyReportSchedule::Custom {
                        day: day_num.round() as u8,
                        second_of_day,
                        delay,
                    }
                }
                other => {
                    return Err(SetupValidationError::single(
                        "report.monthly_schedule",
                        format!("无效月报排期：{other}"),
                    ));
                }
            };
            schedule.validate().map_err(|err| {
                SetupValidationError::single("report.monthly_schedule", err.to_string())
            })?;
            Some(ReportFrequency::Monthly { schedule })
        }
        other => {
            return Err(SetupValidationError::single(
                "report.frequency",
                format!("无效财报频率：{other}"),
            ));
        }
    };

    // 4. 公司系统
    let simulation_mode = get_bool(values, &defaults, "company.simulation_mode")?;
    if simulation_mode {
        require_supported(
            &features.company_system_simulation,
            "company.simulation_mode",
            "公司系统 Simulation 模式",
        )?;
        return Err(SetupValidationError::single(
            "company.simulation_mode",
            "公司系统 Simulation 模式尚未实现",
        ));
    }
    let company_enabled = get_bool(values, &defaults, "company.enabled")?;
    let mut stamp_tax_locked_zero = false;
    setup.company_system = None;
    setup.dividend_tax_mode = None;
    setup.flat_withholding_bp = None;
    setup.rights_offering_enabled = false;
    setup.issuer_repurchase_enabled = false;
    setup.par_value_per_share = None;
    setup.auto_corporate_foundation = false;

    if company_enabled {
        require_supported(
            &features.company_system_simple,
            "company.enabled",
            "公司系统",
        )?;
        let tax_mode = match get_string(values, &defaults, "company.tax_mode")? {
            "FlatWithholding" => {
                require_supported(
                    &features.dividend_tax_flat_withholding,
                    "company.tax_mode",
                    "简税模式",
                )?;
                CashDividendTaxMode::FlatWithholding
            }
            "AShareIndividual" => {
                require_supported(
                    &features.dividend_tax_ashare_individual,
                    "company.tax_mode",
                    "大 A 分红税模式",
                )?;
                CashDividendTaxMode::AShareIndividual
            }
            "Exempt" => {
                require_supported(
                    &features.dividend_tax_exempt,
                    "company.tax_mode",
                    "不扣税模式",
                )?;
                stamp_tax_locked_zero = true;
                CashDividendTaxMode::Exempt
            }
            other => {
                return Err(SetupValidationError::single(
                    "company.tax_mode",
                    format!("未知现金分红税务模式：{other}"),
                ));
            }
        };
        let flat_bp = if tax_mode == CashDividendTaxMode::FlatWithholding {
            let bp_num = get_number(values, &defaults, "company.flat_withholding_bp")?;
            if !(0.0..=10_000.0).contains(&bp_num) || (bp_num - bp_num.round()).abs() > 1e-6 {
                return Err(SetupValidationError::single(
                    "company.flat_withholding_bp",
                    "简税比例必须为 0–10000 bp 的整数",
                ));
            }
            Some(bp_num.round() as u32)
        } else {
            None
        };
        let rights_enabled = get_bool(values, &defaults, "company.rights_offering_enabled")?;
        if rights_enabled {
            require_supported(
                &features.rights_offering,
                "company.rights_offering_enabled",
                "配股／增发",
            )?;
        }
        let repurchase_enabled = get_bool(values, &defaults, "company.issuer_repurchase_enabled")?;
        if repurchase_enabled {
            require_supported(
                &features.issuer_repurchase,
                "company.issuer_repurchase_enabled",
                "发行人回购",
            )?;
        }
        let par_value_yuan = get_number(values, &defaults, "company.par_value_yuan")?;
        let par_value = parse_yuan_to_cents(
            par_value_yuan,
            "company.par_value_yuan",
            "每股面值",
            1,
            100_000,
        )?;
        setup.company_operations = None;
        setup.groups.clear();
        setup.company_system = Some(build_default_company_system_config(
            &setup.stocks,
            par_value,
        )?);
        setup.dividend_tax_mode = Some(tax_mode);
        setup.flat_withholding_bp = flat_bp;
        setup.rights_offering_enabled = rights_enabled;
        setup.issuer_repurchase_enabled = repurchase_enabled;
        setup.par_value_per_share = Some(par_value);
        setup.auto_corporate_foundation = true;
    }

    // 5. 交易税费
    let commission_enabled = get_bool(values, &defaults, "fees.commission_enabled")?;
    if commission_enabled {
        let rate_pct = get_number(values, &defaults, "fees.commission_rate_pct")?;
        if !(0.0..=MAX_RATE_PCT).contains(&rate_pct) {
            return Err(SetupValidationError::single(
                "fees.commission_rate_pct",
                format!("交易佣金率必须在 0% 到 {MAX_RATE_PCT}% 之间"),
            ));
        }
        setup.config.commission_rate = rate_pct / 100.0;
        match get_string(values, &defaults, "fees.commission_min_mode")? {
            "standard" => {
                setup.config.commission_min = Money::from_cents(STANDARD_MIN_COMMISSION_CENTS)
            }
            "none" => setup.config.commission_min = Money::from_cents(0),
            "custom" => {
                let yuan = get_number(values, &defaults, "fees.commission_min_yuan")?;
                setup.config.commission_min = parse_yuan_to_cents(
                    yuan,
                    "fees.commission_min_yuan",
                    "最低佣金",
                    0,
                    MAX_COMMISSION_MIN_CENTS,
                )?;
            }
            other => {
                return Err(SetupValidationError::single(
                    "fees.commission_min_mode",
                    format!("未知最低佣金规则：{other}"),
                ));
            }
        }
    } else {
        setup.config.commission_rate = 0.0;
        setup.config.commission_min = Money::from_cents(0);
    }

    if stamp_tax_locked_zero {
        setup.config.stamp_tax_rate = 0.0;
    } else {
        let stamp_enabled = get_bool(values, &defaults, "fees.stamp_tax_enabled")?;
        if stamp_enabled {
            let rate_pct = get_number(values, &defaults, "fees.stamp_tax_rate_pct")?;
            if !(0.0..=MAX_RATE_PCT).contains(&rate_pct) {
                return Err(SetupValidationError::single(
                    "fees.stamp_tax_rate_pct",
                    format!("卖出印花税率必须在 0% 到 {MAX_RATE_PCT}% 之间"),
                ));
            }
            setup.config.stamp_tax_rate = rate_pct / 100.0;
        } else {
            setup.config.stamp_tax_rate = 0.0;
        }
    }

    // 公司系统非 Exempt 模式下，ADR-0040 要求印花税率为现行 A 股标准
    if company_enabled && !stamp_tax_locked_zero {
        setup.config.stamp_tax_rate = ASHARE_STAMP_TAX_RATE;
    }

    // 6. 宽基 ETF 与平准基金
    let etf_enabled = get_bool(values, &defaults, "etf.enabled")?;
    let mut base_stocks: Vec<StockSpec> = setup
        .stocks
        .into_iter()
        .filter(|s| s.category != SecurityCategory::BroadMarketEtf)
        .collect();
    if etf_enabled {
        let constituents = compute_constituent_weights_bp(&base_stocks)?;
        let etf_spec = build_default_broad_etf_spec();
        let etf_code = etf_spec.code.clone();
        base_stocks.push(etf_spec);
        setup.stocks = base_stocks;
        setup.etf_market = Some(EtfMarketConfig {
            etf_code: etf_code.clone(),
            constituents,
            half_spread_bp: 10,
            quote_order_qty: 500_000,
            inventory_skew_bp: 0,
            market_maker_initial_cash: Money::ZERO,
            market_maker_initial_etf_shares: 0,
            hedging_enabled: true,
        });
        let stab_enabled = get_bool(values, &defaults, "etf.stabilization_enabled")?;
        if stab_enabled {
            let preset = match get_string(values, &defaults, "etf.stabilization_preset")? {
                "Mild" => StabilizationPreset::Mild,
                "Standard" => StabilizationPreset::Standard,
                "Strong" => StabilizationPreset::Strong,
                other => {
                    return Err(SetupValidationError::single(
                        "etf.stabilization_preset",
                        format!("未知平准基金强度预设：{other}"),
                    ));
                }
            };
            let policy = match get_string(values, &defaults, "etf.stabilization_inventory_policy")?
            {
                "CounterCyclicalHoldCash" => StabilizationInventoryPolicy::CounterCyclicalHoldCash,
                "RebalanceToTarget" => StabilizationInventoryPolicy::RebalanceToTarget,
                other => {
                    return Err(SetupValidationError::single(
                        "etf.stabilization_inventory_policy",
                        format!("未知平准基金仓位策略：{other}"),
                    ));
                }
            };
            let (initial_cash, unlimited_cash) =
                match get_string(values, &defaults, "etf.stabilization_funding_mode")? {
                    "Finite" => {
                        let cash_yi =
                            get_number(values, &defaults, "etf.stabilization_initial_cash_yi")?;
                        if !cash_yi.is_finite() || !(10.0..=100_000.0).contains(&cash_yi) {
                            return Err(SetupValidationError::single(
                                "etf.stabilization_initial_cash_yi",
                                "平准基金初始资金量必须在 10–100000 亿元之间",
                            ));
                        }
                        let cents = (cash_yi * 10_000_000_000.0).round() as i64;
                        (Money::from_cents(cents.max(1)), false)
                    }
                    "Unlimited" => (
                        Money::from_cents(crate::etf::STABILIZATION_UNLIMITED_INITIAL_CASH_CENTS),
                        true,
                    ),
                    other => {
                        return Err(SetupValidationError::single(
                            "etf.stabilization_funding_mode",
                            format!("未知平准基金资金模式：{other}"),
                        ));
                    }
                };
            setup.stabilization_fund = Some(build_stabilization_config(
                etf_code,
                preset,
                policy,
                initial_cash,
                unlimited_cash,
            ));
        } else {
            setup.stabilization_fund = None;
        }
    } else {
        setup.stocks = base_stocks;
        setup.etf_market = None;
        setup.stabilization_fund = None;
    }

    setup
        .validate()
        .map_err(|err| SetupValidationError::form(err.to_string()))?;
    Ok(setup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GameConfig;
    use crate::session::{NpcSetup, SIMULATION_POLICY_ID};
    use crate::strategy::{HotParams, InstParams, RetailParams, StrategyParams};
    use crate::GameSession;

    fn sample_base_setup() -> SessionSetup {
        let stocks = vec![
            StockSpec {
                code: StockCode("600101".to_owned()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(1120),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                tick: Money::from_cents(1),
                total_shares: 8_928_571_429,
                float_shares: 3_571_428_571,
            },
            StockSpec {
                code: StockCode("002156".to_owned()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(2735),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                tick: Money::from_cents(1),
                total_shares: 2_925_045_704,
                float_shares: 2_047_531_993,
            },
            StockSpec {
                code: StockCode("300260".to_owned()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(3680),
                category: SecurityCategory::ChiNext,
                limit_pct: 0.20,
                tick: Money::from_cents(1),
                total_shares: 815_217_391,
                float_shares: 611_413_043,
            },
            StockSpec {
                code: StockCode("600610".to_owned()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(755),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                tick: Money::from_cents(1),
                total_shares: 1_059_602_649,
                float_shares: 847_682_119,
            },
            StockSpec {
                code: StockCode("000812".to_owned()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(285),
                category: SecurityCategory::StMainBoard,
                limit_pct: 0.10,
                tick: Money::from_cents(1),
                total_shares: 1_052_631_579,
                float_shares: 842_105_263,
            },
        ];
        SessionSetup {
            runtime_sync_policy: crate::RuntimeSyncPolicy::EveryTick,
            stocks,
            company_operations: None,
            groups: vec![],
            company_system: None,
            dividend_tax_mode: None,
            flat_withholding_bp: None,
            rights_offering_enabled: false,
            issuer_repurchase_enabled: false,
            par_value_per_share: None,
            auto_corporate_foundation: false,
            report_frequency: None,
            npcs: NpcSetup {
                retail_count: 10,
                inst_count: 2,
                hot_count: 1,
                retail_cash_median: Money::from_cents(200_000_000),
            },
            config: GameConfig::proposed_defaults(),
            strategy_params: StrategyParams {
                retail: RetailParams {
                    arrival_rate: 0.55,
                    order_size_mean: 2_000,
                    chase_prob: 0.4,
                },
                inst: InstParams {
                    margin: 0.02,
                    order_size: 50_000,
                },
                hot: HotParams {
                    lookback: 20,
                    trend_threshold: 0.03,
                    order_size: 30_000,
                },
            },
            ticks_per_day: 15_300,
            auction_ticks: 900,
            closing_auction_ticks: 180,
            history_len: 20,
            t1_enabled: true,
            float_allocation: FloatAllocation {
                between_kinds: BetweenKindDistribution::Percentage {
                    retail: 0.45,
                    inst: 0.53,
                    hot: 0.02,
                },
                within_kind: WithinKindDistribution::Random,
            },
            start_date: CivilDate::from_ymd(2030, 1, 1).expect("valid date"),
            simulation_policy_id: SIMULATION_POLICY_ID.to_owned(),
            etf_market: None,
            stabilization_fund: None,
        }
    }

    #[test]
    fn schema_has_unique_field_ids_and_valid_defaults() {
        let schema = new_game_setup_schema();
        assert_eq!(schema.schema_version, SETUP_SCHEMA_VERSION);
        assert!(!schema.groups.is_empty());

        let mut seen = BTreeSet::new();
        for group in &schema.groups {
            for field in &group.fields {
                assert!(seen.insert(field.id.clone()), "重复的字段 ID: {}", field.id);
            }
        }

        let defaults = default_setup_values(&schema);
        let resolved = resolve_new_game_setup(sample_base_setup(), &defaults)
            .expect("默认 Schema 值必须解析为合法 SessionSetup");
        GameSession::new(resolved, 42).expect("解析后的默认 SessionSetup 必须可成功开局");
    }

    #[test]
    fn resolves_etf_stabilization_and_minute_granularity() {
        let schema = new_game_setup_schema();
        let mut values = default_setup_values(&schema);
        values.insert(
            "tick_granularity".to_owned(),
            SetupFieldValue::String("1m".to_owned()),
        );
        values.insert("etf.enabled".to_owned(), SetupFieldValue::Bool(true));
        values.insert(
            "etf.stabilization_enabled".to_owned(),
            SetupFieldValue::Bool(true),
        );
        values.insert(
            "etf.stabilization_preset".to_owned(),
            SetupFieldValue::String("Strong".to_owned()),
        );
        values.insert(
            "etf.stabilization_inventory_policy".to_owned(),
            SetupFieldValue::String("RebalanceToTarget".to_owned()),
        );

        let resolved =
            resolve_new_game_setup(sample_base_setup(), &values).expect("ETF + 平准基金解析成功");
        assert_eq!(resolved.ticks_per_day, 255);
        assert_eq!(resolved.auction_ticks, 15);
        assert_eq!(resolved.closing_auction_ticks, 3);
        let etf = resolved.etf_market.as_ref().expect("应启用 ETF");
        assert_eq!(etf.etf_code.0.as_str(), DEFAULT_BROAD_ETF_CODE);
        assert_eq!(
            etf.constituents.iter().map(|c| c.weight_bp).sum::<u32>(),
            10_000
        );
        let stab = resolved
            .stabilization_fund
            .as_ref()
            .expect("应启用平准基金");
        assert_eq!(stab.preset, StabilizationPreset::Strong);
        assert_eq!(
            stab.inventory_policy,
            StabilizationInventoryPolicy::RebalanceToTarget
        );
        GameSession::new(resolved, 7).expect("ETF + 平准基金配置必须可开局");
    }

    #[test]
    fn resolves_company_exempt_and_locks_stamp_tax_to_zero() {
        let schema = new_game_setup_schema();
        let mut values = default_setup_values(&schema);
        values.insert("company.enabled".to_owned(), SetupFieldValue::Bool(true));
        values.insert(
            "company.tax_mode".to_owned(),
            SetupFieldValue::String("Exempt".to_owned()),
        );
        values.insert(
            "fees.stamp_tax_enabled".to_owned(),
            SetupFieldValue::Bool(true),
        );
        values.insert(
            "fees.stamp_tax_rate_pct".to_owned(),
            SetupFieldValue::Number(0.05),
        );

        let resolved =
            resolve_new_game_setup(sample_base_setup(), &values).expect("不扣税公司局解析成功");
        assert!(resolved.company_system.is_some());
        assert_eq!(
            resolved.dividend_tax_mode,
            Some(CashDividendTaxMode::Exempt)
        );
        assert_eq!(resolved.config.stamp_tax_rate, 0.0);
    }

    #[test]
    fn rejects_unknown_field_and_invalid_monthly_schedule_explicitly() {
        let schema = new_game_setup_schema();
        let mut unknown = default_setup_values(&schema);
        unknown.insert("nonexistent.field".to_owned(), SetupFieldValue::Bool(true));
        let err = resolve_new_game_setup(sample_base_setup(), &unknown).unwrap_err();
        assert!(err.field_errors.contains_key("nonexistent.field"));

        let mut missing_schedule = default_setup_values(&schema);
        missing_schedule.insert(
            "report.frequency".to_owned(),
            SetupFieldValue::String("Monthly".to_owned()),
        );
        let err = resolve_new_game_setup(sample_base_setup(), &missing_schedule).unwrap_err();
        assert!(err.field_errors.contains_key("report.monthly_schedule"));
    }

    #[test]
    fn rejects_unsupported_rights_offering_and_simulation_mode() {
        let schema = new_game_setup_schema();
        let mut rights = default_setup_values(&schema);
        rights.insert("company.enabled".to_owned(), SetupFieldValue::Bool(true));
        rights.insert(
            "company.rights_offering_enabled".to_owned(),
            SetupFieldValue::Bool(true),
        );
        let err = resolve_new_game_setup(sample_base_setup(), &rights).unwrap_err();
        assert!(err
            .field_errors
            .contains_key("company.rights_offering_enabled"));

        let mut sim = default_setup_values(&schema);
        sim.insert(
            "company.simulation_mode".to_owned(),
            SetupFieldValue::Bool(true),
        );
        let err = resolve_new_game_setup(sample_base_setup(), &sim).unwrap_err();
        assert!(err.field_errors.contains_key("company.simulation_mode"));
    }

    #[test]
    fn resolves_stabilization_custom_cash_and_unlimited_funding_modes() {
        let schema = new_game_setup_schema();

        // 1. 自定义资金量（500 亿元）
        let mut custom = default_setup_values(&schema);
        custom.insert("etf.enabled".to_owned(), SetupFieldValue::Bool(true));
        custom.insert(
            "etf.stabilization_enabled".to_owned(),
            SetupFieldValue::Bool(true),
        );
        custom.insert(
            "etf.stabilization_funding_mode".to_owned(),
            SetupFieldValue::String("Finite".to_owned()),
        );
        custom.insert(
            "etf.stabilization_initial_cash_yi".to_owned(),
            SetupFieldValue::Number(500.0),
        );
        let resolved_custom =
            resolve_new_game_setup(sample_base_setup(), &custom).expect("500亿元配置应合法");
        let stab_custom = resolved_custom
            .stabilization_fund
            .as_ref()
            .expect("应启用平准基金");
        assert!(!stab_custom.unlimited_cash);
        assert_eq!(stab_custom.initial_cash, Money::from_cents(5_000_000_000_000));
        GameSession::new(resolved_custom, 11).expect("自定义资金量应可开局");

        // 2. 无限资金模式（50 万亿元流动性池 + 不设单日买入上限）
        let mut unlimited = default_setup_values(&schema);
        unlimited.insert("etf.enabled".to_owned(), SetupFieldValue::Bool(true));
        unlimited.insert(
            "etf.stabilization_enabled".to_owned(),
            SetupFieldValue::Bool(true),
        );
        unlimited.insert(
            "etf.stabilization_funding_mode".to_owned(),
            SetupFieldValue::String("Unlimited".to_owned()),
        );
        let resolved_unlimited =
            resolve_new_game_setup(sample_base_setup(), &unlimited).expect("无限资金模式应合法");
        let stab_unlimited = resolved_unlimited
            .stabilization_fund
            .as_ref()
            .expect("应启用平准基金");
        assert!(stab_unlimited.unlimited_cash);
        assert_eq!(
            stab_unlimited.initial_cash,
            Money::from_cents(crate::etf::STABILIZATION_UNLIMITED_INITIAL_CASH_CENTS)
        );
        GameSession::new(resolved_unlimited, 12).expect("无限资金模式应可开局");

        // 3. 超出范围的自定义资金量必须显式报错
        let mut invalid = custom.clone();
        invalid.insert(
            "etf.stabilization_initial_cash_yi".to_owned(),
            SetupFieldValue::Number(5.0),
        );
        let err = resolve_new_game_setup(sample_base_setup(), &invalid).unwrap_err();
        assert!(err
            .field_errors
            .contains_key("etf.stabilization_initial_cash_yi"));
    }

    #[test]
    fn resolves_custom_player_starting_cash_with_10000_yi_default() {
        let schema = new_game_setup_schema();
        let defaults = default_setup_values(&schema);

        // 1. 默认 10000 亿元 = 100_000_000_000_000 分
        let resolved_default =
            resolve_new_game_setup(sample_base_setup(), &defaults).expect("默认开局资金应合法");
        assert_eq!(
            resolved_default.config.starting_cash,
            Money::from_cents(100_000_000_000_000)
        );
        GameSession::new(resolved_default, 21).expect("默认 10000 亿元应可开局");

        // 2. 自定义 25.5 亿元 = 255_000_000_000 分
        let mut custom = defaults.clone();
        custom.insert(
            "player.starting_cash_yi".to_owned(),
            SetupFieldValue::Number(25.5),
        );
        let resolved_custom =
            resolve_new_game_setup(sample_base_setup(), &custom).expect("25.5 亿元应合法");
        assert_eq!(
            resolved_custom.config.starting_cash,
            Money::from_cents(255_000_000_000)
        );

        // 3. 越界值必须显式报错
        let mut too_small = defaults.clone();
        too_small.insert(
            "player.starting_cash_yi".to_owned(),
            SetupFieldValue::Number(0.0),
        );
        assert!(resolve_new_game_setup(sample_base_setup(), &too_small)
            .unwrap_err()
            .field_errors
            .contains_key("player.starting_cash_yi"));

        let mut too_large = defaults;
        too_large.insert(
            "player.starting_cash_yi".to_owned(),
            SetupFieldValue::Number(200_000.0),
        );
        assert!(resolve_new_game_setup(sample_base_setup(), &too_large)
            .unwrap_err()
            .field_errors
            .contains_key("player.starting_cash_yi"));
    }
}
