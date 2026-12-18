//! 每日市场内部状态监控快照：汇总全市场资金、空仓/持仓人数、仓位分布与分股持仓结构。
//!
//! 本模块为纯只读统计，面向玩家/开发者监控模拟市场健康度：
//! - 仅在开局/恢复基线与每个自然日日终结算后更新一次，盘中不逐 tick 扫描账户；
//! - 严格以权威账户现金、持仓与当日收盘/最新价核算，不估算、不编造初始总资金。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{AccountKind, GameSession, SessionError, StockId};
use crate::calendar::CivilDate;
use crate::error::ValidationFault;
use crate::money::Money;

/// 监控快照的统计时点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum MarketMonitorPhase {
    /// 开局首次运行前或读档恢复后的基线快照。
    InitialBaseline,
    /// 自然日日终清簿结算后的每日快照。
    DayEnd,
}

/// 监控统计的账户分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum MarketMonitorAccountKind {
    Player,
    Retail,
    Inst,
    Hot,
}

/// 分账户类别的资金与持仓概况。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct MarketMonitorCategoryStats {
    pub kind: MarketMonitorAccountKind,
    pub account_count: u32,
    pub empty_accounts: u32,
    pub holding_accounts: u32,
    pub total_cash: Money,
    pub total_market_value: Money,
    /// 类内总持股数（十进制整数字符串，防止跨股合计超过 u32 或 JS 安全整数范围）。
    pub total_shares: String,
}

/// 按股票仓位占比（持仓市值 / 总资产）划分的账户分布桶。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct MarketMonitorPositionBucket {
    pub label: String,
    pub account_count: u32,
}

/// 分股票的持有人数与各类账户持股分布。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct MarketMonitorStockStats {
    pub code: StockId,
    pub last_price: Money,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub float_shares: u64,
    pub holder_accounts: u32,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub player_shares: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub retail_shares: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub inst_shares: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub hot_shares: u64,
}

/// 每日市场内部状态监控快照。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct MarketMonitorSnapshot {
    pub civil_date: CivilDate,
    pub trading_day: u32,
    pub phase: MarketMonitorPhase,
    /// 本局新开时的全市场初始总现金（分）；读档恢复时为 None，不编造历史开局值。
    pub initial_total_cash: Option<Money>,
    /// 当前全市场总现金（分，含所有已登记账户）。
    pub current_total_cash: Money,
    /// 当前全市场持仓总市值（分，按各股最新价/日终收盘价核算）。
    pub current_total_market_value: Money,
    pub total_accounts: u32,
    pub empty_position_accounts: u32,
    pub holding_accounts: u32,
    pub categories: Vec<MarketMonitorCategoryStats>,
    pub position_buckets: Vec<MarketMonitorPositionBucket>,
    pub stocks: Vec<MarketMonitorStockStats>,
}

fn checked_money_from_i128(cents: i128) -> Result<Money, SessionError> {
    let value =
        i64::try_from(cents).map_err(|_| SessionError::InvalidSave(ValidationFault::bare(1107)))?;
    Ok(Money::from_cents(value))
}

impl GameSession {
    /// 计算当前权威账户与行情状态的市场监控快照（纯只读，不修改任何会话或 RNG 状态）。
    pub fn compute_market_monitor(
        &self,
        initial_total_cash: Option<Money>,
        phase: MarketMonitorPhase,
    ) -> Result<MarketMonitorSnapshot, SessionError> {
        let mut stock_prices = Vec::with_capacity(self.state.setup.stocks.len());
        let mut stock_stats = Vec::with_capacity(self.state.setup.stocks.len());
        for spec in &self.state.setup.stocks {
            let stock_id = self
                .state
                .stocks
                .id(&spec.code.0)
                .expect("配置股票必须已入目录");
            let last_price = self
                .state
                .markets
                .get(&stock_id)
                .map(|m| m.last_price())
                .unwrap_or(spec.initial_price);
            stock_prices.push((stock_id, last_price));
            stock_stats.push(MarketMonitorStockStats {
                code: stock_id,
                last_price,
                float_shares: spec.float_shares,
                holder_accounts: 0,
                player_shares: 0,
                retail_shares: 0,
                inst_shares: 0,
                hot_shares: 0,
            });
        }

        let mut category_cash = [0_i128; 4];
        let mut category_mv = [0_i128; 4];
        let mut category_shares = [0_u64; 4];
        let mut category_accounts = [0_u32; 4];
        let mut category_empty = [0_u32; 4];
        let mut category_holding = [0_u32; 4];

        let mut bucket_counts = [0_u32; 5];
        let mut total_cash_i128: i128 = 0;
        let mut total_mv_i128: i128 = 0;
        let mut total_accounts: u32 = 0;
        let mut empty_position_accounts: u32 = 0;
        let mut holding_accounts: u32 = 0;

        for account in self.state.accounts.values() {
            let cash = i128::from(account.cash().cents());
            let mut account_mv: i128 = 0;
            let mut account_shares: u64 = 0;
            let cat_idx = match account.kind() {
                AccountKind::Player => Some(0usize),
                AccountKind::Retail => Some(1usize),
                AccountKind::Inst => Some(2usize),
                AccountKind::Hot => Some(3usize),
                AccountKind::IssuerRepurchase
                | AccountKind::EtfMarketMaker
                | AccountKind::StabilizationFund => None,
            };

            for (idx, (stock_id, price)) in stock_prices.iter().enumerate() {
                let qty = account.position(stock_id).map_or(0, |p| p.qty());
                if qty == 0 {
                    continue;
                }
                account_shares = account_shares.saturating_add(u64::from(qty));
                let mv = i128::from(price.cents()) * i128::from(qty);
                account_mv = account_mv
                    .checked_add(mv)
                    .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1107)))?;
                let st = &mut stock_stats[idx];
                st.holder_accounts = st.holder_accounts.saturating_add(1);
                match account.kind() {
                    AccountKind::Player => {
                        st.player_shares = st.player_shares.saturating_add(qty);
                    }
                    AccountKind::Retail => {
                        st.retail_shares = st.retail_shares.saturating_add(qty);
                    }
                    AccountKind::Inst => {
                        st.inst_shares = st.inst_shares.saturating_add(qty);
                    }
                    AccountKind::Hot => {
                        st.hot_shares = st.hot_shares.saturating_add(qty);
                    }
                    AccountKind::IssuerRepurchase
                    | AccountKind::EtfMarketMaker
                    | AccountKind::StabilizationFund => {}
                }
            }

            total_cash_i128 = total_cash_i128
                .checked_add(cash)
                .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1107)))?;
            total_mv_i128 = total_mv_i128
                .checked_add(account_mv)
                .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1107)))?;

            let Some(ci) = cat_idx else {
                continue;
            };
            total_accounts = total_accounts.saturating_add(1);
            category_accounts[ci] = category_accounts[ci].saturating_add(1);
            category_cash[ci] = category_cash[ci]
                .checked_add(cash)
                .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1107)))?;
            category_mv[ci] = category_mv[ci]
                .checked_add(account_mv)
                .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1107)))?;
            category_shares[ci] = category_shares[ci].saturating_add(account_shares);

            if account_shares == 0 {
                empty_position_accounts = empty_position_accounts.saturating_add(1);
                category_empty[ci] = category_empty[ci].saturating_add(1);
                bucket_counts[0] = bucket_counts[0].saturating_add(1);
            } else {
                holding_accounts = holding_accounts.saturating_add(1);
                category_holding[ci] = category_holding[ci].saturating_add(1);
                let total_equity = cash + account_mv;
                let ratio_bp = if total_equity <= 0 {
                    10_000
                } else {
                    ((account_mv * 10_000) / total_equity).clamp(0, 10_000)
                };
                let bucket_idx = if ratio_bp < 2_500 {
                    1
                } else if ratio_bp < 5_000 {
                    2
                } else if ratio_bp < 7_500 {
                    3
                } else {
                    4
                };
                bucket_counts[bucket_idx] = bucket_counts[bucket_idx].saturating_add(1);
            }
        }

        let kinds = [
            MarketMonitorAccountKind::Player,
            MarketMonitorAccountKind::Retail,
            MarketMonitorAccountKind::Inst,
            MarketMonitorAccountKind::Hot,
        ];
        let mut categories = Vec::with_capacity(4);
        for (i, kind) in kinds.into_iter().enumerate() {
            categories.push(MarketMonitorCategoryStats {
                kind,
                account_count: category_accounts[i],
                empty_accounts: category_empty[i],
                holding_accounts: category_holding[i],
                total_cash: checked_money_from_i128(category_cash[i])?,
                total_market_value: checked_money_from_i128(category_mv[i])?,
                total_shares: category_shares[i].to_string(),
            });
        }

        let bucket_labels = [
            "空仓 (0%)",
            "轻仓 (0–25%)",
            "中低仓 (25–50%)",
            "中高仓 (50–75%)",
            "重仓 (75–100%)",
        ];
        let position_buckets = bucket_labels
            .into_iter()
            .zip(bucket_counts)
            .map(|(label, account_count)| MarketMonitorPositionBucket {
                label: label.to_owned(),
                account_count,
            })
            .collect();

        Ok(MarketMonitorSnapshot {
            civil_date: self.civil_date(),
            trading_day: self.day(),
            phase,
            initial_total_cash,
            current_total_cash: checked_money_from_i128(total_cash_i128)?,
            current_total_market_value: checked_money_from_i128(total_mv_i128)?,
            total_accounts,
            empty_position_accounts,
            holding_accounts,
            categories,
            position_buckets,
            stocks: stock_stats,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GameConfig;
    use crate::session::{FloatAllocation, NpcSetup, SessionSetup, StockExchange, StockSpec};
    use crate::strategy::{HotParams, InstParams, RetailParams, StrategyParams};
    use crate::{RuntimeSyncPolicy, SecurityCategory, StockCode};

    fn small_setup() -> SessionSetup {
        SessionSetup {
            stocks: vec![StockSpec {
                code: StockCode("600101".to_owned()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(1000),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                tick: Money::from_cents(1),
                total_shares: 100_000,
                float_shares: 50_000,
            }],
            npcs: NpcSetup {
                retail_count: 10,
                inst_count: 2,
                hot_count: 1,
                retail_cash_median: Money::from_cents(10_000_000),
            },
            config: GameConfig::proposed_defaults(),
            strategy_params: StrategyParams {
                retail: RetailParams {
                    arrival_rate: 0.3,
                    order_size_mean: 100,
                    chase_prob: 0.4,
                },
                inst: InstParams {
                    margin: 0.02,
                    order_size: 1_000,
                },
                hot: HotParams {
                    lookback: 2,
                    trend_threshold: 0.02,
                    order_size: 500,
                },
            },
            ticks_per_day: 30,
            auction_ticks: 9,
            closing_auction_ticks: 3,
            history_len: 5,
            t1_enabled: true,
            float_allocation: FloatAllocation::random(),
            start_date: CivilDate::from_ymd(2030, 1, 2).unwrap(),
            simulation_policy_id: "a-share-simulation".to_owned(),
            etf_market: None,
            stabilization_fund: None,
            runtime_sync_policy: RuntimeSyncPolicy::EveryTick,
            report_frequency: None,
            company_operations: None,
            groups: Vec::new(),
            company_system: None,
            dividend_tax_mode: None,
            flat_withholding_bp: None,
            rights_offering_enabled: false,
            issuer_repurchase_enabled: false,
            par_value_per_share: None,
            auto_corporate_foundation: false,
        }
    }

    #[test]
    fn market_monitor_summarizes_cash_empty_accounts_buckets_and_stock_holdings() {
        let session = GameSession::new(small_setup(), 42).expect("valid setup");
        let monitor = session
            .compute_market_monitor(None, MarketMonitorPhase::InitialBaseline)
            .expect("monitor computes cleanly");

        assert_eq!(monitor.civil_date, CivilDate::from_ymd(2030, 1, 2).unwrap());
        assert_eq!(monitor.phase, MarketMonitorPhase::InitialBaseline);
        // 1 玩家 + 10 散户 + 2 机构 + 1 游资 = 14 账户
        assert_eq!(monitor.total_accounts, 14);
        assert_eq!(
            monitor.empty_position_accounts + monitor.holding_accounts,
            monitor.total_accounts
        );
        let bucket_sum: u32 = monitor
            .position_buckets
            .iter()
            .map(|b| b.account_count)
            .sum();
        assert_eq!(bucket_sum, monitor.total_accounts);
        assert_eq!(
            monitor.position_buckets[0].account_count,
            monitor.empty_position_accounts
        );
        // 玩家开局空仓
        let player_cat = monitor
            .categories
            .iter()
            .find(|c| c.kind == MarketMonitorAccountKind::Player)
            .unwrap();
        assert_eq!(player_cat.account_count, 1);
        assert_eq!(player_cat.empty_accounts, 1);
        assert_eq!(player_cat.total_shares, "0");
        // 分股合计必须等于 50_000 流通股
        assert_eq!(monitor.stocks.len(), 1);
        let st = &monitor.stocks[0];
        assert_eq!(
            st.player_shares + st.retail_shares + st.inst_shares + st.hot_shares,
            50_000
        );
        assert!(monitor.current_total_cash.cents() > 0);
        assert_eq!(
            monitor.current_total_market_value,
            Money::from_cents(50_000 * 1000)
        );
    }
}
