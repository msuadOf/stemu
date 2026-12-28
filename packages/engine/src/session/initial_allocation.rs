use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{AccountKind, GameSession, SessionError, StockId};
use crate::error::ValidationFault;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum InitialAllocationKind {
    Retail,
    Inst,
    Hot,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct InitialAllocationCategory {
    pub kind: InitialAllocationKind,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub shares: u64,
    pub account_count: u32,
    pub zero_holders: u32,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct InitialStockAllocation {
    pub code: StockId,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub float_shares: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub unallocated_shares: u64,
    /// 定向分配给 ETF 做市商和平准基金专户的初始底仓份额（非 ETF 股为 0 省略）。
    #[serde(
        default,
        skip_serializing_if = "is_zero_u64",
        with = "crate::orderbook::js_safe_u64"
    )]
    #[ts(optional, type = "number")]
    pub special_account_shares: u64,
    pub categories: Vec<InitialAllocationCategory>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct InitialAllocation {
    pub stocks: Vec<InitialStockAllocation>,
}

impl GameSession {
    pub fn initial_allocation(&self) -> Result<InitialAllocation, SessionError> {
        if !self.fresh_initial_allocation
            || self.tick() != 0
            || self.civil_date() != self.state.setup.start_date
        {
            // fault1100: 初始分配只能在首次开跑前查询（非零 tick/已过开局日/非新局）。
            return Err(SessionError::InvalidSave(ValidationFault::bare(1100)));
        }
        let mut stocks = Vec::with_capacity(self.state.setup.stocks.len());
        for spec in &self.state.setup.stocks {
            let mut categories = [
                InitialAllocationKind::Retail,
                InitialAllocationKind::Inst,
                InitialAllocationKind::Hot,
            ]
            .map(|kind| InitialAllocationCategory {
                kind,
                shares: 0,
                account_count: 0,
                zero_holders: 0,
            });
            let mut special_allocated: u64 = 0;
            for account in self.state.accounts.values() {
                let position_code = self
                    .state
                    .stocks
                    .id(&spec.code.0)
                    .expect("配置股票必须已入目录");
                let quantity = account
                    .position(&position_code)
                    .map_or(0, |position| position.qty());
                let category = match account.kind() {
                    AccountKind::Retail => &mut categories[0],
                    AccountKind::Inst => &mut categories[1],
                    AccountKind::Hot => &mut categories[2],
                    // 玩家与发行人回购专户不属于 NPC 分配类目；开局持股必须为零
                    //（专户 B4b 开立时零持仓，获批回购计划后才有真实持仓——
                    // 那时已不满足本查询的「首次开跑前」前提）。
                    AccountKind::Player | AccountKind::IssuerRepurchase => {
                        if quantity != 0 {
                            // fault1101: 初始玩家持股非零。槽0 待 C 批数值化（原文本为代码串 "{}"，spec.code.0）。
                            return Err(SessionError::InvalidSave(ValidationFault::new(
                                1101,
                                vec![0],
                            )));
                        }
                        continue;
                    }
                    // ETF 做市商与平准基金专户的初始底仓由独立配置分配，计入已分配流通盘守恒，不混入三类 NPC。
                    AccountKind::EtfMarketMaker | AccountKind::StabilizationFund => {
                        special_allocated =
                            special_allocated.checked_add(quantity).ok_or_else(|| {
                                SessionError::InvalidSave(ValidationFault::bare(1104))
                            })?;
                        continue;
                    }
                };
                // fault1102: 初始分配账户人数（u32）溢出。
                category.account_count = category
                    .account_count
                    .checked_add(1)
                    .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1102)))?;
                // fault1103: 初始分配类内股数（u32）溢出。
                category.shares = category
                    .shares
                    .checked_add(quantity)
                    .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1103)))?;
                if quantity == 0 {
                    category.zero_holders += 1;
                }
            }
            // 成份股划转进 ETF 基金托管专户锁仓的股数计入专户分配，保证全市场流通盘严格守恒。
            if let Some(vault) = &self.state.etf_custody {
                if let Some(&locked) = vault.locked_constituents.get(&spec.code) {
                    special_allocated = special_allocated
                        .checked_add(locked)
                        .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1104)))?;
                }
            }
            // fault1104: 初始分配三类 NPC + 专户合计股数（u32）溢出。
            let allocated = categories
                .iter()
                .try_fold(special_allocated, |total, category| {
                    total.checked_add(category.shares)
                })
                .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1104)))?;
            let unallocated_shares = spec.float_shares.checked_sub(allocated).ok_or_else(|| {
                // fault1105: 初始分配超过流通盘。槽0 待 C 批数值化（原文本为代码串 "{}"，spec.code.0）。
                SessionError::InvalidSave(ValidationFault::new(1105, vec![0]))
            })?;
            if unallocated_shares > 0
                && categories.iter().any(|category| category.account_count > 0)
            {
                // fault1106: 存在 NPC 但初始流通盘未完整分配。槽0 待 C 批数值化（原文本为代码串 "{}"，spec.code.0）。
                return Err(SessionError::InvalidSave(ValidationFault::new(
                    1106,
                    vec![0],
                )));
            }
            stocks.push(InitialStockAllocation {
                code: self
                    .state
                    .stocks
                    .id(&spec.code.0)
                    .expect("配置股票必须已入目录"),
                float_shares: spec.float_shares,
                unallocated_shares,
                special_account_shares: special_allocated,
                categories: categories.into(),
            });
        }
        Ok(InitialAllocation { stocks })
    }
}

/// 虚拟前史只提供建仓成本，不向本局写入成交。按交易量抽取建仓日，
/// 用当日收盘价近似持仓均价。按风格复用周、月、季度及完整前史窗口。
pub(super) struct OpeningCosts(Vec<(u64, crate::Money)>, Option<crate::Money>);

mod last_observation;

impl OpeningCosts {
    pub(super) fn new(history: &super::DailyCandleHistory) -> Self {
        let mut volume = 0;
        Self(
            history
                .iter_rev()
                .map(|day| {
                    volume += day.volume;
                    (volume, day.close)
                })
                .collect(),
            history.iter_rev().next().map(|day| day.open),
        )
    }

    pub(super) fn sample(
        &self,
        strategy: &crate::strategy::StrategyState,
        qty: u64,
        ticks_per_day: u64,
        rng: &mut super::SplitMix64,
    ) -> crate::Money {
        use crate::strategy::{InstitutionStyle, RetailStyle, StrategyProfile::*};
        let profile = strategy.profile();
        let days = match profile {
            Hot(_) | Retail(RetailStyle::Momentum | RetailStyle::Panic) => 5,
            Retail(RetailStyle::Noise | RetailStyle::DipBuyer)
            | Institution(InstitutionStyle::ActiveTrader) => crate::strategy::SMA_SHORT_WINDOW,
            Institution(InstitutionStyle::Growth | InstitutionStyle::Balanced) => {
                crate::strategy::SMA_LONG_WINDOW
            }
            Retail(RetailStyle::Dormant | RetailStyle::LongTerm)
            | Institution(InstitutionStyle::DeepValue | InstitutionStyle::Defensive) => {
                self.0.len()
            }
        };
        let seed = rng.next_u64();
        let draw = seed % self.0[days - 1].0;
        let entry = self.0.partition_point(|(volume, _)| *volume <= draw);
        let (Retail(style), crate::strategy::StrategyState::ZiNoise(retail)) = (profile, strategy)
        else {
            return self.0[entry].1;
        };
        let data = retail.strategy_data();
        let daily_observation =
            1.0 - (1.0 - data.base_observation_probability).powf(ticks_per_day as f64);
        self.surviving_cost(
            entry,
            style,
            &data,
            qty,
            daily_observation,
            &mut super::SplitMix64::new(seed),
        )
    }

    /// 按收盘价估计换手成本，虚拟前史最后一日改用抽样观察价。前史没有逐笔成交，
    /// 每日最多评估一次。建仓日不可卖，昨收首次触线留给首日的真实决策。
    fn surviving_cost(
        &self,
        entry: usize,
        style: crate::strategy::RetailStyle,
        data: &crate::strategy::StrategyData,
        qty: u64,
        daily_observation: f64,
        rng: &mut super::SplitMix64,
    ) -> crate::Money {
        use crate::behavior::{threshold_action, PositionAction};
        use crate::strategy::Rng;
        let mut cost = self.0[entry].1.cents();
        if data.arrival_rate == 0.0 {
            return crate::Money::from_cents(cost);
        }
        for day in (0..entry).rev() {
            let close = if day == 0 {
                let Some(open) = self.1 else { break };
                let Some(observed) = last_observation::observed_price(
                    entry,
                    open.cents(),
                    self.0[0].1.cents(),
                    daily_observation,
                    rng.next_f64(),
                ) else {
                    break;
                };
                observed
            } else {
                self.0[day].1.cents()
            };
            let pnl = (close - cost) as f64 / cost as f64;
            let loss = pnl <= -data.stop_loss_threshold;
            if (!loss && pnl < data.take_profit_threshold)
                || (day != 0 && rng.next_f64() >= daily_observation)
            {
                continue;
            }
            // 日线无法推断盘中大盘急跌，只使用成本触线信号。
            match threshold_action(style, loss, false, rng).0 {
                PositionAction::Exit => cost = close,
                PositionAction::Reduce => {
                    let remainder = qty % 100;
                    let retained = remainder + (qty / 2).saturating_sub(remainder) / 100 * 100;
                    let total = i128::from(cost) * i128::from(retained)
                        + i128::from(close) * i128::from(qty - retained);
                    cost = ((total + i128::from(qty / 2)) / i128::from(qty)) as i64;
                }
                _ => {}
            }
        }
        crate::Money::from_cents(cost)
    }
}

#[cfg(test)]
fn opening_history(days: &[(i64, i64)]) -> OpeningCosts {
    let candles = days
        .iter()
        .enumerate()
        .map(|(i, &(open, close))| super::DailyCandle {
            time: (i as i64 - days.len() as i64) * 86_400,
            open: crate::Money::from_cents(open),
            high: crate::Money::from_cents(open.max(close)),
            low: crate::Money::from_cents(open.min(close)),
            close: crate::Money::from_cents(close),
            volume: 100,
            trade_stats: None,
        })
        .collect::<Vec<_>>();
    OpeningCosts::new(&super::DailyCandleHistory::from(candles))
}

#[test]
fn opening_costs_read_the_latest_open_from_daily_history() {
    let costs = opening_history(&[(1000, 1000), (910, 890)]);
    assert_eq!(costs.1, Some(crate::Money::from_cents(910)));
    assert_eq!(
        costs.0,
        vec![
            (100, crate::Money::from_cents(890)),
            (200, crate::Money::from_cents(1000))
        ]
    );
}

#[test]
fn opening_cost_tracks_individual_exits_reductions_and_last_close_risk() {
    use crate::strategy::{RetailStyle::*, StrategyData};
    let cost = |style, data: &StrategyData, path: &[i64]| {
        // 保留原收盘路径。最后一日高开 1%，使前一天已经减仓的账户
        // 在收盘前观察时尚未再次触线，昨收的新增风险留给首日。
        let [entry, prior, last] = *path else {
            panic!("预期三天价格路径")
        };
        let history =
            opening_history(&[(entry, entry), (entry, prior), (prior + prior / 100, last)]);
        history
            .surviving_cost(
                path.len() - 1,
                style,
                data,
                400,
                1.0,
                &mut super::SplitMix64::new(7),
            )
            .cents()
    };
    let mut data = StrategyData::retail(1.0, 100, 0.5);
    assert_eq!(cost(Panic, &data, &[1000, 900, 890]), 900);
    assert_eq!(cost(Momentum, &data, &[1000, 900, 890]), 950);
    // 同一收盘路径改为平开，收盘前观察时也已触线，应再次减仓。
    let flat_open = opening_history(&[(1000, 1000), (1000, 900), (900, 890)]);
    assert_eq!(
        flat_open
            .surviving_cost(2, Momentum, &data, 400, 1.0, &mut super::SplitMix64::new(7))
            .cents(),
        925
    );
    assert_eq!(cost(Panic, &data, &[1000, 1100, 1110]), 1100);
    assert_eq!(cost(Panic, &data, &[1000, 1000, 900]), 1000);
    data.stop_loss_threshold = 0.15;
    assert_eq!(cost(Panic, &data, &[1000, 900, 890]), 1000);
    data.arrival_rate = 0.0;
    assert_eq!(cost(Panic, &data, &[1000, 1100, 1110]), 1000);
}

#[test]
fn prior_day_observation_updates_only_shares_already_owned() {
    use crate::strategy::{RetailStyle::Panic, StrategyData};
    let data = StrategyData::retail(1.0, 100, 0.5);
    let cost = |entry, open, close, probability| {
        let history = opening_history(&[(1000, 1000), (open, close)]);
        history
            .surviving_cost(
                entry,
                Panic,
                &data,
                400,
                probability,
                &mut super::SplitMix64::new(7),
            )
            .cents()
    };
    assert_eq!(cost(1, 900, 900, 1.0), 900);
    assert_eq!(cost(1, 1100, 1100, 1.0), 1100);
    assert_eq!(cost(1, 900, 900, 0.0), 1000);
    assert_eq!(cost(0, 900, 1000, 1.0), 1000);
    // 盘中估值在昨收之前，最后一分才触线的仓位留给真实首日。
    assert_eq!(cost(1, 1000, 950, 1.0), 1000);
}
