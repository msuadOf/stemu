//! 按已提交的行情与预算，估算相同委托每笔可申报的整手数。
//!
//! 选择按证券类别封顶的客户端可使用此接口。预估不占用资源，不校验交易时段、
//! 连续竞价价格笼子或零股卖出资格，最终受理仍以市场处理委托时的结果为准。

use super::SecurityCategory;
use crate::config::buy_order_reservation;
pub use crate::market::DailyPriceLimits;
use crate::quantity::A_SHARE_LOT_SIZE;
use crate::{ConfigError, GameConfig, Money, MoneyError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OrderPreviewError {
    #[error("限价 {price:?} 超出日价格区间 [{lower:?}, {upper:?}]")]
    InvalidPrice {
        price: Money,
        lower: Money,
        upper: Money,
    },
    #[error("买入数量 {qty} 须为正整数手且不超过单笔上限 {max_qty} 股或份")]
    InvalidBuyQty { qty: u64, max_qty: u64 },
    #[error("每批至少一笔")]
    EmptyBatch,
    #[error("可用资金和待确认金额须非负，实际为 {available:?} 和 {queued:?}")]
    InvalidCash { available: Money, queued: Money },
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Money(#[from] MoneyError),
}

/// 单笔委托的预估依据。金额和价格为分，数量为股或份，手数按申报单位换算。
#[derive(Clone, Copy, Debug)]
pub struct OrderPreview {
    buy_price: Money,
    max_qty: u64,
}

impl OrderPreview {
    /// 指定限价按原价估算，市价买入（`None`）按所给区间上限预留。
    pub fn new(
        category: SecurityCategory,
        limits: DailyPriceLimits,
        limit: Option<Money>,
    ) -> Result<Self, OrderPreviewError> {
        let price = limit.unwrap_or(limits.upper());
        if price < limits.lower() || price > limits.upper() {
            return Err(OrderPreviewError::InvalidPrice {
                price,
                lower: limits.lower(),
                upper: limits.upper(),
            });
        }
        Ok(Self {
            buy_price: price,
            max_qty: u64::from(category.max_order_qty(limit.is_none())),
        })
    }

    /// 本次预估采用的单笔上限（股或份）。
    pub fn max_qty(&self) -> u64 {
        self.max_qty
    }

    /// 新买单的单笔资金需求（含佣金与过户费）。多笔分别计算最低佣金。
    pub fn buy_cash(&self, config: &GameConfig, qty: u64) -> Result<Money, OrderPreviewError> {
        if qty == 0 || qty > self.max_qty || !qty.is_multiple_of(A_SHARE_LOT_SIZE) {
            return Err(OrderPreviewError::InvalidBuyQty {
                qty,
                max_qty: self.max_qty,
            });
        }
        config.validate()?;
        Ok(buy_order_reservation(
            config,
            self.buy_price,
            qty,
            Money::ZERO,
        )?)
    }

    /// 可用资金已扣在簿占用，待确认金额仅含本版本尚未反映的入队委托。
    /// 按笔均分后再计算整手数，差一分也不能透支。
    pub fn max_buy_lots(
        &self,
        config: &GameConfig,
        available_cash: Money,
        queued_cash: Money,
        count: u16,
    ) -> Result<u64, OrderPreviewError> {
        if count == 0 {
            return Err(OrderPreviewError::EmptyBatch);
        }
        if available_cash < Money::ZERO || queued_cash < Money::ZERO {
            return Err(OrderPreviewError::InvalidCash {
                available: available_cash,
                queued: queued_cash,
            });
        }
        config.validate()?;
        let remaining = available_cash.sub(queued_cash)?.max(Money::ZERO);
        let cash = Money::from_cents(remaining.cents() / i64::from(count));
        let gross_qty = (cash.cents() / self.buy_price.cents()) as u64;
        let mut high = self.max_qty.min(gross_qty) / A_SHARE_LOT_SIZE;
        let mut low = 0;
        while low < high {
            let lots = low + (high - low).div_ceil(2);
            let qty = lots * A_SHARE_LOT_SIZE;
            if buy_order_reservation(config, self.buy_price, qty, Money::ZERO)? <= cash {
                low = lots;
            } else {
                high = lots - 1;
            }
        }
        Ok(low)
    }

    /// 可卖量已扣 T+1 锁定和在簿占用，另扣本证券尚未反映的入队卖量。
    /// 只估算整手额度，余下零股仍留在持仓中。
    pub fn max_sell_lots(
        &self,
        sellable_qty: u64,
        queued_qty: u64,
        count: u16,
    ) -> Result<u64, OrderPreviewError> {
        if count == 0 {
            return Err(OrderPreviewError::EmptyBatch);
        }
        let per_order = sellable_qty.saturating_sub(queued_qty) / u64::from(count);
        Ok(self.max_qty.min(per_order) / A_SHARE_LOT_SIZE)
    }
}
