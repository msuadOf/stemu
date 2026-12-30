//! 只记录发单时的判断。清算时按订单序号关联实际成交，不重新运行策略。
use crate::behavior::{DecisionReason, PositionAction};
use crate::plans::{PlanOpinion, SignalComponent};
use crate::strategy::RetailStyle;
use crate::AccountId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpeningMotive {
    Retail {
        account: AccountId,
        style: RetailStyle,
        action: PositionAction,
        reason: DecisionReason,
        score: Option<i32>,
        driver: Option<SignalComponent>,
        basis: Option<(crate::Money, crate::Money)>,
        observed_bp: Option<i32>,
        threshold_bp: Option<i32>,
    },
    Inventory {
        account: AccountId,
        side: crate::orderbook::Side,
        indicative: i64,
        matched: u64,
    },
    Plan {
        account: AccountId,
        opinion: PlanOpinion,
    },
}

impl OpeningMotive {
    pub(super) fn describe(self) -> (AccountId, String, String) {
        use DecisionReason::*;
        match self {
            Self::Inventory {
                account,
                side,
                indicative,
                matched,
            } => {
                let category = match side {
                    crate::orderbook::Side::Buy => "机构底仓低吸",
                    crate::orderbook::Side::Sell => "机构底仓高抛",
                };
                let detail = format!(
                    "{category}，前拍虚拟参考价 {}.{:02} 元，匹配量 {matched} 股",
                    indicative / 100,
                    indicative % 100
                );
                (account, category.into(), detail)
            }
            Self::Plan { account, opinion } => {
                let source = match opinion.source {
                    crate::plans::OpinionSource::Fundamental => "基本面",
                    crate::plans::OpinionSource::Trend => "趋势",
                    crate::plans::OpinionSource::PriceVolume => "量价",
                    crate::plans::OpinionSource::Technical => "技术指标",
                    crate::plans::OpinionSource::Experience => "经验",
                    crate::plans::OpinionSource::Blended => "综合分析",
                };
                let category = format!("机构按{source}执行计划");
                let detail = format!("{category}，信号分 {:+}", opinion.signal_score_bp);
                (account, category, detail)
            }
            Self::Retail {
                account,
                style,
                action,
                reason,
                score,
                driver,
                basis,
                observed_bp,
                threshold_bp,
            } => {
                let label = match reason {
                    PositionRisk if action == PositionAction::Add => "跌至止损线后逆势补仓",
                    PositionRisk => "触发个人止损线",
                    TakeProfit => "触发个人止盈线",
                    AccountDrawdown => "账户净值回撤",
                    LiquidityNeed => "为下一次调仓备款",
                    ProfitGiveback => "持仓盈利回吐",
                    BreakEvenRelief => "此前买入受挫，回本减仓",
                    BroadMarketRisk => "大盘普跌规避风险",
                    Momentum => "跟随动量",
                    Pullback => "回调信号",
                    RangeBreakout => "放量突破区间高点",
                    RangeBreakdown => "跌破区间低点",
                    InsufficientHistory => "缺少完整30分钟行情，随机调仓",
                    BaselinePositioning => "随机调整仓位",
                    PersonalAnalysis => match driver {
                        Some(SignalComponent::Fundamental) => "个人判断以基本面为主",
                        Some(SignalComponent::Trend) => "个人判断以趋势为主",
                        Some(SignalComponent::PriceVolume) => "个人判断以量价为主",
                        Some(SignalComponent::Technical) => "个人判断以技术指标为主",
                        Some(SignalComponent::ExperienceCost) => "个人判断以经验成本为主",
                        None => "个人综合判断",
                    },
                    other => {
                        return (
                            account,
                            format!("{other:?}"),
                            format!("{other:?}，{action:?}"),
                        )
                    }
                };
                let action = match action {
                    PositionAction::TryBuy => "尝试建仓",
                    PositionAction::Add => "加仓",
                    PositionAction::Reduce => "减仓",
                    PositionAction::Exit => "计划清仓",
                    PositionAction::Hold => "持有",
                    PositionAction::Watch => "观察",
                };
                let mut detail = format!("{label}，{action}（{style:?}）");
                if let Some(score) = score {
                    detail.push_str(&format!("，综合分 {score:+}"));
                }
                if let Some((cost, price)) = basis {
                    detail.push_str(&format!(
                        "，成本 {:.2} 元，观察价 {:.2} 元",
                        cost.cents() as f64 / 100.,
                        price.cents() as f64 / 100.
                    ));
                }
                if let Some(value) = observed_bp {
                    let name = match reason {
                        AccountDrawdown => "账户回撤",
                        LiquidityNeed => "现金占净值比例",
                        ProfitGiveback => "持仓峰值回撤",
                        _ => "持仓收益率",
                    };
                    detail.push_str(&format!("，{name} {:+.2}%", f64::from(value) / 100.));
                }
                if let Some(value) = threshold_bp {
                    detail.push_str(&format!("，触发线 {:+.2}%", f64::from(value) / 100.));
                }
                (account, label.into(), detail)
            }
        }
    }
}
