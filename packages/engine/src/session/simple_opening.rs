//! Simple 首次开局时为每只股票分配独立的两户。读档仅验证所属股票，不重配资产。
use super::*;

pub(super) fn validate(setup: &SessionSetup) -> Result<(), SessionError> {
    let n = setup.stocks.len();
    if setup.npcs.retail_count as usize != n || setup.npcs.inst_count as usize != n {
        // fault1075：数量依次为股票、散户、机构。
        return Err(SessionError::InvalidSetup(ValidationFault::new(
            1075,
            vec![
                n as u64,
                u64::from(setup.npcs.retail_count),
                u64::from(setup.npcs.inst_count),
            ],
        )));
    }
    // fault1076：两类各需要至少一股初始底仓，零权重不能悄悄改为正权重。
    if setup.stocks.iter().any(|s| s.float_shares < 2)
        || matches!(setup.float_allocation.between_kinds, BetweenKindDistribution::Percentage { retail, inst, .. } if retail == 0.0 || inst == 0.0)
    {
        return Err(SessionError::InvalidSetup(ValidationFault::bare(1076)));
    }
    Ok(())
}

pub(super) struct Pair {
    price: Money,
    retail: u64,
    inst: u64,
}

pub(super) fn pairs(setup: &SessionSetup, seed: u64) -> Vec<Pair> {
    // ADR-0041 的 StockId 顺序与证券代码序一致，不依赖配置输入顺序。
    let mut specs: Vec<_> = setup.stocks.iter().collect();
    specs.sort_unstable_by_key(|spec| &spec.code);
    specs
        .into_iter()
        .map(|spec| {
            let shares = spec.float_shares;
            // 类内仅一户。随机分配的散户权重取 30% 至 50%，不消费 Real 的抽样流。
            let retail = match setup.float_allocation.between_kinds {
                BetweenKindDistribution::Random => {
                    let percent =
                        30 + SplitMix64::new(seed ^ stock_code_hash(&spec.code)).next_u64() % 21;
                    ((u128::from(shares) * u128::from(percent) + 50) / 100) as u64
                }
                BetweenKindDistribution::Percentage { retail, inst, .. } => {
                    (shares as f64 * (retail / (retail + inst))).round() as u64
                }
            }
            .clamp(1, shares - 1);
            Pair {
                price: spec.initial_price,
                retail,
                inst: shares - retail,
            }
        })
        .collect()
}

impl Pair {
    pub(super) fn account(
        &self,
        id: AccountId,
        kind: AccountKind,
        stock: StockId,
        zero_cash: bool,
    ) -> Result<Account, SessionError> {
        let qty = match kind {
            AccountKind::Retail => self.retail,
            AccountKind::Inst => self.inst,
            _ => unreachable!("Simple 只为散户和机构定向配资"),
        };
        // 初始底仓为历史持股，成本按初价计。开局现金与该户底仓市值相等，显式零现金除外。
        let cash = if zero_cash {
            Money::ZERO
        } else {
            self.price.mul_shares(qty)?
        };
        let mut account = Account::new(id, kind, cash);
        account.grant_position(stock, qty, self.price)?;
        Ok(account)
    }
}
