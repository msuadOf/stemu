//! 个人交易计划的权威状态类型：账户+股票唯一、可跨日、只以真实成交计进度。
//!
//! 复用既有身份类型（AccountId/StockId/Side/OrderId），不建立平行体系；
//! 对母单执行子状态仅持可选订单 id 引用，不复制订单/冻结逻辑。
//! 事件转移（观察/接受/成交/修订/暂停/恢复/到期/日终）见 [`super::revision`]。

use super::validation::{validate_open, PlanError};
use super::PlanPolicy;
use crate::account::StockId;
use crate::orderbook::{AccountId, OrderId, Side};

/// 账户内单调分配的稳定计划身份；不包含分组或线程身份。
#[derive(
    Copy,
    Clone,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    Hash,
    Debug,
    serde::Serialize,
    serde::Deserialize,
    ts_rs::TS,
)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlanId {
    pub owner: AccountId,
    #[serde(with = "crate::orderbook::canonical_u64_decimal")]
    #[ts(type = "string")]
    pub sequence: u64,
}

impl PlanId {
    /// 数值 radix 键；字节序与数值 owner、sequence 的 Ord 一致。
    pub(super) fn key_bytes(self) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&self.owner.0.to_be_bytes());
        bytes[8..].copy_from_slice(&self.sequence.to_be_bytes());
        bytes
    }

    /// 在身份上下文后附加该错误的其它数值字段。
    pub fn error_context_with(self, suffix: impl IntoIterator<Item = u64>) -> Vec<u64> {
        let mut context = self.error_context();
        context.extend(suffix);
        context
    }

    /// wire 数值错误上下文：owner 高/低 u32、sequence 高/低 u32。
    pub fn error_context(self) -> Vec<u64> {
        vec![
            self.owner.0 >> 32,
            self.owner.0 & 0xffff_ffff,
            self.sequence >> 32,
            self.sequence & 0xffff_ffff,
        ]
    }
}

/// 计划目标：目标仓位（权益占比 bp）或目标股数，两者都可表达。
/// 股数目标才有股数级完成/超额语义；比例目标由预算换算层转成股数。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub enum PlanTarget {
    /// 目标股数（正数）。
    ShareCount(
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        u64,
    ),
    /// 目标仓位，0..=10000 基点。
    PositionFractionBp(u32),
}

/// 执行紧迫度：独立于估值的执行状态字段，决策逻辑在 urgency 中实现。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub enum Urgency {
    Patient,
    Normal,
    Urgent,
}

/// 暂停原因：跌势加速 / 风险压力 / 被动不利选择。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub enum PauseReason {
    IntradayDropAcceleration,
    RiskPressure,
    AdverseSelection,
}

/// 恢复原因：恢复须下一本人观察。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub enum ResumeReason {
    /// 暂停触发条件解除。
    TriggerCleared,
    /// 本人观察后重新确认观点。
    OpinionReaffirmed,
}

/// 终止原因：到期 / 无资金 / 撤销 / 超目标成交。绝不用于冒充真实完成。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub enum TerminationReason {
    /// 有效期届满。
    HorizonExpired,
    /// 可用资金不足以继续执行（数据化原因，不调用引擎）。
    FundsUnavailable,
    /// 主动撤销。
    Cancelled,
    /// 真实成交超过目标（零股等边缘），如实入账后终止。
    FilledBeyondTarget,
}

/// 计划状态：Active / Paused / Completed / Terminated。
/// `Completed` 仅用于真实完成（累计真实成交到达份额目标）。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub enum PlanStatus {
    Active,
    Paused { reason: PauseReason },
    Completed,
    Terminated { reason: TerminationReason },
}

/// 个人观点来源（分析族）。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub enum OpinionSource {
    Fundamental,
    Trend,
    PriceVolume,
    Technical,
    Experience,
    Blended,
}

/// 观点快照：综合判断分数 S（由上游计算）与来源。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct PlanOpinion {
    pub signal_score_bp: i32,
    pub source: OpinionSource,
}

/// 复核条件：触发下次复核的阈值与上次复核基线；由会话决策链基于这些条件决定是否复核。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct ReviewConditions {
    pub min_signal_delta_bp: i32,
    pub min_price_change_bp: i32,
    pub last_review_signal_score_bp: i32,
    pub last_review_trading_day: u64,
    /// 上次本人实际复核时该发行人的价格与个人信息获取次数。
    pub last_review_price: Option<crate::Money>,
    pub last_review_acquired_count: u32,
    #[serde(deserialize_with = "deserialize_review_resources")]
    pub last_review_resources: Option<ReviewResources>,
}

/// 上次本人复核时的资源事实，而非当前账户的另一份预留账本。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct ReviewResources {
    pub cash: crate::Money,
    pub frozen_cash: crate::Money,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub held_qty: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub t1_locked: u64,
}

impl ReviewResources {
    pub(crate) fn is_valid(self) -> bool {
        self.cash >= crate::Money::ZERO
            && self.frozen_cash >= crate::Money::ZERO
            && self.frozen_cash <= self.cash
            && self.t1_locked <= self.held_qty
    }
}

fn deserialize_review_resources<'de, Decoder: serde::Deserializer<'de>>(
    decoder: Decoder,
) -> Result<Option<ReviewResources>, Decoder::Error> {
    serde::Deserialize::deserialize(decoder)
}

/// 开户请求：一个账户对一只股票开一个方向的计划（类型化参数组）。
#[derive(Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlanOpen {
    pub account: AccountId,
    pub code: StockId,
    pub direction: Side,
    pub target: PlanTarget,
    pub opinion: PlanOpinion,
    /// 信心，0..=10000 bp。
    pub confidence_bp: u32,
    pub urgency: Urgency,
    /// 有效期（交易日数，日内策略为 1，其他风格可跨日）。
    pub horizon_trading_days: u32,
    pub created_trading_day: u64,
}

/// 母单执行子状态：一次执行腿的调度参数与唯一在途子单事实。
///
/// ADR-0015（2026-09-10 修订）把母单语义并入 `TradingPlan` 的执行子状态；
/// 这里是计划执行侧的**唯一**可变状态——子单限价、单次最大数量、执行腿到期
/// 分钟、在途子单 id 及其未成交数量。会话侧不得再持有这些字段的第二份可变
/// 镜像；执行层只读投影或经 [`super::PlanBook`] 的事实入口推进。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlanExecutionLeg {
    /// 单次重新报价所允许的最大子单数量。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub(in crate::plans) child_qty: u64,
    /// 子单限价（同向再判断只修订此值，不重置已成交进度）。
    pub(in crate::plans) limit_price: crate::Money,
    /// 本执行腿停止续发子单的绝对市场分钟。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub(in crate::plans) expires_market_minute: u64,
    /// 计划本体所引用子单的未成交数量；与订单簿剩余严格一致；无子单时为 `None`。
    #[serde(with = "crate::orderbook::js_safe_opt_u64")]
    #[ts(type = "number | null")]
    pub(in crate::plans) active_child_remaining_qty: Option<u64>,
}

impl PlanExecutionLeg {
    /// 仅测试/存档边界用的直接构造器：生产路径一律经 `PlanBook::install_execution`。
    #[cfg(test)]
    pub(crate) fn from_facts_for_tests(
        child_qty: u64,
        limit_price: crate::Money,
        expires_market_minute: u64,
        active_child_remaining_qty: Option<u64>,
    ) -> Self {
        Self {
            child_qty,
            limit_price,
            expires_market_minute,
            active_child_remaining_qty,
        }
    }

    pub const fn child_qty(&self) -> u64 {
        self.child_qty
    }
    pub const fn limit_price(&self) -> crate::Money {
        self.limit_price
    }
    pub const fn expires_market_minute(&self) -> u64 {
        self.expires_market_minute
    }
    pub const fn active_child_remaining_qty(&self) -> Option<u64> {
        self.active_child_remaining_qty
    }
}

/// 可跨日的个人交易计划：每账户+股票唯一、版本化修订、真实成交计进度。
#[derive(Clone, Eq, PartialEq, Debug, serde::Serialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TradingPlan {
    pub(in crate::plans) plan_id: PlanId,
    pub(in crate::plans) account: AccountId,
    pub(in crate::plans) code: StockId,
    pub(in crate::plans) direction: Side,
    pub(in crate::plans) target: PlanTarget,
    /// 累计真实成交（按当前方向计；反向修订开新进度，旧腿真实成交留在账户里）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub(in crate::plans) filled_qty: u64,
    pub(in crate::plans) opinion: PlanOpinion,
    pub(in crate::plans) confidence_bp: u32,
    pub(in crate::plans) urgency: Urgency,
    pub(in crate::plans) status: PlanStatus,
    /// 修订版本号，开户为 1，每次修订 +1。
    pub(in crate::plans) version: u32,
    pub(in crate::plans) last_revision: Option<super::revision::RevisionRecord>,
    /// 最近一次恢复携带的显式原因（恢复交易日见 last_event_trading_day）。
    pub(in crate::plans) last_resume: Option<ResumeReason>,
    pub(in crate::plans) created_trading_day: u64,
    pub(in crate::plans) horizon_trading_days: u32,
    pub(in crate::plans) review: ReviewConditions,
    /// 在途子单身份的唯一引用；纯计划事件与生产执行共用，不在执行侧复制。
    pub(in crate::plans) active_child_order_id: Option<OrderId>,
    /// 母单执行子状态；`None` 表示尚未开始执行（未提交过子单）或执行腿已随
    /// 反向修订/终止/到期/日终一并结束。旧 `ParentOrderPlan` 镜像已删除。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub(in crate::plans) execution: Option<PlanExecutionLeg>,
    /// 最近一次已接受事件的交易日，事件时间必须单调不减。
    pub(in crate::plans) last_event_trading_day: u64,
}

impl TradingPlan {
    pub fn code(&self) -> &StockId {
        &self.code
    }

    pub fn plan_id(&self) -> PlanId {
        self.plan_id
    }

    pub fn account(&self) -> AccountId {
        self.account
    }

    pub fn direction(&self) -> Side {
        self.direction
    }

    pub fn target(&self) -> PlanTarget {
        self.target
    }

    pub fn filled_qty(&self) -> u64 {
        self.filled_qty
    }

    pub fn opinion(&self) -> PlanOpinion {
        self.opinion
    }

    pub fn confidence_bp(&self) -> u32 {
        self.confidence_bp
    }

    pub fn urgency(&self) -> Urgency {
        self.urgency
    }

    pub fn status(&self) -> PlanStatus {
        self.status
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn last_revision(&self) -> Option<super::revision::RevisionRecord> {
        self.last_revision
    }

    pub fn last_resume(&self) -> Option<ResumeReason> {
        self.last_resume
    }

    pub fn created_trading_day(&self) -> u64 {
        self.created_trading_day
    }

    pub fn horizon_trading_days(&self) -> u32 {
        self.horizon_trading_days
    }

    pub(crate) fn validate_horizon(&self) -> Result<(), PlanError> {
        super::validation::validate_horizon(self.created_trading_day, self.horizon_trading_days)
    }

    pub fn review(&self) -> ReviewConditions {
        self.review
    }

    /// 母单执行子状态的只读投影；`None` 表示当前没有执行腿。
    pub fn execution(&self) -> Option<&PlanExecutionLeg> {
        self.execution.as_ref()
    }

    pub fn active_child_order_id(&self) -> Option<OrderId> {
        self.active_child_order_id
    }

    pub fn active_child_remaining_qty(&self) -> Option<u64> {
        self.execution
            .as_ref()
            .and_then(|leg| leg.active_child_remaining_qty)
    }

    pub fn last_event_trading_day(&self) -> u64 {
        self.last_event_trading_day
    }

    /// 本人复核的临时紧迫度输入；只改变副本，不生成修订事件或修改权威计划。
    pub(crate) fn review_preview(&self, direction: Side, confidence_bp: u32) -> Self {
        let mut preview = self.clone();
        preview.direction = direction;
        preview.confidence_bp = confidence_bp;
        preview
    }

    /// 资源事实已由 PlanBook 在按 id 查询前校验；此处只记录该计划的复核基线。
    pub(in crate::plans) fn record_resource_review(&mut self, resources: ReviewResources) {
        self.review.last_review_resources = Some(resources);
    }

    /// 记录本计划实际观察到的事实，不预留账户资产。
    pub(in crate::plans) fn record_review(
        &mut self,
        trading_day: u64,
        price: crate::Money,
        acquired_count: u32,
    ) -> Result<(), PlanError> {
        self.ensure_event_allowed("review", trading_day, false)?;
        if price.cents() <= 0 {
            return Err(PlanError::SaveInconsistent {
                detail: format!("plan {:?} reviewed a nonpositive price", self.plan_id),
            });
        }
        self.review.last_review_trading_day = trading_day;
        self.review.last_review_price = Some(price);
        self.review.last_review_acquired_count = acquired_count;
        self.last_event_trading_day = trading_day;
        Ok(())
    }

    /// 由开户请求构造（先验证字段）。
    pub fn from_open(
        plan_id: PlanId,
        open: PlanOpen,
        policy: &PlanPolicy,
    ) -> Result<Self, PlanError> {
        validate_open(&open)?;
        if plan_id.owner != open.account {
            return Err(PlanError::PlanOwnerMismatch {
                plan_id,
                account: open.account,
            });
        }
        Ok(Self {
            plan_id,
            account: open.account,
            code: open.code,
            direction: open.direction,
            target: open.target,
            filled_qty: 0,
            opinion: open.opinion,
            confidence_bp: open.confidence_bp,
            urgency: open.urgency,
            status: PlanStatus::Active,
            version: 1,
            last_revision: None,
            last_resume: None,
            created_trading_day: open.created_trading_day,
            horizon_trading_days: open.horizon_trading_days,
            review: ReviewConditions {
                min_signal_delta_bp: policy.review_signal_delta_bp,
                min_price_change_bp: policy.review_price_change_bp,
                last_review_signal_score_bp: open.opinion.signal_score_bp,
                last_review_trading_day: open.created_trading_day,
                last_review_price: None,
                last_review_acquired_count: 0,
                last_review_resources: None,
            },
            active_child_order_id: None,
            execution: None,
            last_event_trading_day: open.created_trading_day,
        })
    }

    /// 有效期覆盖的最后一个交易日（含开户日共 `horizon_trading_days` 天）。
    pub fn last_valid_trading_day(&self) -> u64 {
        self.created_trading_day + u64::from(self.horizon_trading_days - 1)
    }

    /// 本方向累计目标减去真实成交。恰好完成为 `Some(0)`，比例目标或超额为 `None`。
    pub fn remaining_share_qty(&self) -> Option<u64> {
        match self.target {
            PlanTarget::ShareCount(target_qty) => target_qty.checked_sub(self.filled_qty),
            PlanTarget::PositionFractionBp(_) => None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self.status,
            PlanStatus::Completed | PlanStatus::Terminated { .. }
        )
    }

    /// 显式终止（撤销 / 无资金等）：Active 与 Paused 均可终止。
    pub(super) fn terminate(
        &mut self,
        reason: TerminationReason,
        trading_day: u64,
    ) -> Result<(), PlanError> {
        self.ensure_event_allowed("terminate", trading_day, false)?;
        self.status = PlanStatus::Terminated { reason };
        self.active_child_order_id = None;
        self.execution = None;
        self.last_event_trading_day = trading_day;
        Ok(())
    }
}

impl<'de> serde::Deserialize<'de> for TradingPlan {
    fn deserialize<Decoder: serde::Deserializer<'de>>(
        decoder: Decoder,
    ) -> Result<Self, Decoder::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct InvestorLeg {
            #[serde(with = "crate::orderbook::js_safe_u64")]
            child_qty: u64,
            limit_price: crate::Money,
            #[serde(with = "crate::orderbook::js_safe_u64")]
            expires_market_minute: u64,
            // 只有投资者子单的派生余量可缺。恢复时按真实订单重建，保留显式值供冲突检查。
            #[serde(default, with = "crate::orderbook::js_safe_opt_u64")]
            active_child_remaining_qty: Option<u64>,
        }
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            plan_id: PlanId,
            account: AccountId,
            code: StockId,
            direction: Side,
            target: PlanTarget,
            #[serde(with = "crate::orderbook::js_safe_u64")]
            filled_qty: u64,
            opinion: PlanOpinion,
            confidence_bp: u32,
            urgency: Urgency,
            status: PlanStatus,
            version: u32,
            last_revision: Option<super::revision::RevisionRecord>,
            last_resume: Option<ResumeReason>,
            created_trading_day: u64,
            horizon_trading_days: u32,
            review: ReviewConditions,
            active_child_order_id: Option<OrderId>,
            execution: Option<InvestorLeg>,
            last_event_trading_day: u64,
        }
        let raw = Raw::deserialize(decoder)?;
        if raw.plan_id.owner != raw.account {
            return Err(serde::de::Error::custom(PlanError::PlanOwnerMismatch {
                plan_id: raw.plan_id,
                account: raw.account,
            }));
        }
        super::validation::validate_horizon(raw.created_trading_day, raw.horizon_trading_days)
            .map_err(serde::de::Error::custom)?;
        Ok(Self {
            plan_id: raw.plan_id,
            account: raw.account,
            code: raw.code,
            direction: raw.direction,
            target: raw.target,
            filled_qty: raw.filled_qty,
            opinion: raw.opinion,
            confidence_bp: raw.confidence_bp,
            urgency: raw.urgency,
            status: raw.status,
            version: raw.version,
            last_revision: raw.last_revision,
            last_resume: raw.last_resume,
            created_trading_day: raw.created_trading_day,
            horizon_trading_days: raw.horizon_trading_days,
            review: raw.review,
            active_child_order_id: raw.active_child_order_id,
            execution: raw.execution.map(|leg| PlanExecutionLeg {
                child_qty: leg.child_qty,
                limit_price: leg.limit_price,
                expires_market_minute: leg.expires_market_minute,
                active_child_remaining_qty: leg.active_child_remaining_qty,
            }),
            last_event_trading_day: raw.last_event_trading_day,
        })
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    #[test]
    fn review_preview_preserves_authoritative_plan_and_wire_facts() {
        let plan = TradingPlan::from_open(
            PlanId {
                owner: AccountId(1),
                sequence: 7,
            },
            PlanOpen {
                account: AccountId(1),
                code: StockId(0),
                direction: Side::Buy,
                target: PlanTarget::ShareCount(100),
                opinion: PlanOpinion {
                    signal_score_bp: 3000,
                    source: OpinionSource::Blended,
                },
                confidence_bp: 8000,
                urgency: Urgency::Normal,
                horizon_trading_days: 5,
                created_trading_day: 0,
            },
            &PlanPolicy::default(),
        )
        .unwrap();
        let original = serde_json::to_value(&plan).unwrap();
        let preview = plan.review_preview(Side::Sell, 5000);
        let mut expected = original.clone();
        expected["direction"] = serde_json::json!(Side::Sell);
        expected["confidence_bp"] = serde_json::json!(5000);
        assert_eq!(serde_json::to_value(&preview).unwrap(), expected);
        assert_eq!(serde_json::to_value(&plan).unwrap(), original);
        let restored: TradingPlan = serde_json::from_value(expected).unwrap();
        assert_eq!(restored, preview);
    }
}
