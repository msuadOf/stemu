//! 散户为下一次调仓保留选择余地，只表达备款意愿，不冻结或发放资金。
use super::heuristics::RetailPositionDecisionContext;
use super::*;

/// 个人调整步幅代表下一次可能需要的买入预算。缺口相对净值越大，越可能
/// 用本次观察筹款。与继续持仓的权重 1 比较，即使现金为零也可以选择等待。
/// 这是可检验的游戏假设，不是执行层的最低现金比例。
pub(super) fn prepare_cash(
    strategy: &StrategyData,
    total: &SelfView,
    own: &SelfView,
    market: &MarketView,
    risk: &AccountRiskObservation,
    arrival: f64,
) -> Option<PositionDecision> {
    let equity = i128::from(risk.equity.cents());
    let shortfall =
        equity * i128::from(strategy.position_step_bp) / 10_000 - i128::from(own.cash.cents());
    if equity <= 0 || shortfall <= 0 || own.positions.is_empty() || arrival >= strategy.arrival_rate
    {
        return None;
    }

    let probability = strategy.arrival_rate * shortfall as f64 / (equity + shortfall) as f64;
    if arrival >= probability {
        return None;
    }
    // 同一缺口优先从能卖整手的重仓股筹集。无可卖持仓时仍记录锁定的意愿。
    // 按观察价估算，不预支卖单收入；缺口不足一手时不扩大减仓。
    let (code, target_qty, _, _) = own
        .positions
        .iter()
        .filter_map(|(code, position)| {
            // 已全部挂出的可卖股不能再次承担备款，也不能记作 T+1 锁定。
            if position.sellable_qty == 0 && total.positions[code].sellable_qty > 0 {
                return None;
            }
            let price = i128::from(market.stocks[code].last_price.cents());
            assert!(price > 0, "持仓 {code:?} 备款时观察价必须为正");
            let lots = (shortfall / price / 100).min(i128::from(position.qty / 100));
            if lots == 0 {
                return None;
            }
            let sale = u64::try_from(lots * 100).expect("备款股数不超过持仓");
            Some((
                code,
                position.qty - sale,
                (position.sellable_qty >= 100, position.sellable_qty > 0),
                risk.positions[code].market_value.cents(),
            ))
        })
        .max_by_key(|(code, _, available, value)| {
            (*available, *value, std::cmp::Reverse(**code))
        })?;

    let action = if target_qty == 0 {
        PositionAction::Exit
    } else {
        PositionAction::Reduce
    };
    let target_fraction = target_qty as f64 * market.stocks[code].last_price.cents() as f64
        / risk.equity.cents() as f64;
    Some(
        RetailPositionDecisionContext::from_observations(code, own, market, risk)
            .decision_for_target_qty(
                action,
                DecisionReason::LiquidityNeed,
                target_qty,
                target_fraction,
            ),
    )
}
