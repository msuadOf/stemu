use super::*;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CausalError {
    #[error("causal 读取游标 {start} 超出已发布事实数量 {len}")]
    CursorOutOfBounds { start: usize, len: usize },
    #[error("duplicate or out-of-order fact sequence {0}")]
    Sequence(u64),
    #[error("duplicate submission {0:?}")]
    DuplicateOrder(OrderId),
    #[error("unknown or mismatched order {0:?}")]
    OrderMismatch(OrderId),
    #[error("duplicate or mismatched fill {0:?}")]
    FillMismatch(OrderId),
    #[error("quantity conservation failed for {0:?}")]
    Conservation(OrderId),
    #[error("diagnostic arithmetic overflow")]
    Overflow,
    #[error("time moved backwards at fact {0}")]
    Time(u64),
    #[error(
        "stock clock domain mismatch at fact {sequence}: expected {expected:?}, actual {actual:?}"
    )]
    StockClock {
        sequence: u64,
        expected: Option<StockId>,
        actual: Option<StockId>,
    },
    #[error("execution does not reconcile with bilateral fills")]
    ExecutionMismatch,
    #[error("diagnostic observation restarted at restore; pre-restore origins are unavailable")]
    RestoredObservation,
    #[error("budget allocation exceeds available cash at fact {0}")]
    Budget(u64),
}

#[derive(Clone, Debug, Serialize)]
pub struct OrderLifecycle {
    pub origin: OrderOrigin,
    pub submitted_at: FactTime,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub source_sequence: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub filled_qty: u64,
    /// 股数按订单实际成交角色拆分，同一订单可以先主动成交、再挂簿被动成交。
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub active_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub passive_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub auction_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub canceled_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub aborted_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub open_qty: u64,
    pub terminal_reason: Option<Termination>,
    #[serde(serialize_with = "decimal::optional")]
    pub lifetime_market_minutes: Option<u64>,
    pub lifetime_civil_seconds: Option<i64>,
    pub censored_reason: Option<&'static str>,
    #[serde(serialize_with = "crate::money::cents_decimal::serialize")]
    pub filled_value: i64,
}

#[derive(Debug, Serialize)]
pub struct CausalReport {
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub seed: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub submitted_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub filled_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub canceled_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub aborted_qty: u64,
    #[serde(serialize_with = "crate::diagnostics::serialize_u64_decimal")]
    pub open_qty: u64,
    pub filled_submitted_ratio: Option<f64>,
    pub ratio_absent_reason: Option<&'static str>,
    pub orders: Vec<OrderLifecycle>,
    #[serde(serialize_with = "decimal::delays")]
    pub information_delays: Vec<(u64, i64)>,
    pub direction_persistence: Option<f64>,
    pub direction_absent_reason: Option<&'static str>,
    pub impacts: Vec<ImpactSample>,
    pub recoveries: Vec<RecoverySample>,
    pub observation_end: Option<FactTime>,
}
