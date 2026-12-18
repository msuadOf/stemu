use super::npc_split::SessionReadView;
use super::{GameSession, StepFatal, TickShadowPlan};
use crate::session::account_book::AccountBook;
use crate::{AccountId, Money, StockId};
use std::collections::BTreeMap;

/// DecisionAndContinuation 观察、AccountValidation 预留的资源均来自报价过期后的事实；每个账户只准备一次。
#[derive(Clone)]
pub struct DecisionResourceSnapshot {
    accounts: AccountBook,
    configured_stocks: BTreeMap<StockId, Money>,
    reservations: super::LiveReservations,
}

impl std::fmt::Debug for DecisionResourceSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DecisionResourceSnapshot")
            .field("account_count", &self.accounts.len())
            .field("configured_stocks", &self.configured_stocks)
            .field("reservations", &self.reservations)
            .finish()
    }
}

impl PartialEq for DecisionResourceSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.configured_stocks == other.configured_stocks
            && self.reservations == other.reservations
            && self.accounts.len() == other.accounts.len()
            && self.accounts.iter().zip(other.accounts.iter()).all(
                |((left_id, left), (right_id, right))| {
                    left_id == right_id
                        && left.cash() == right.cash()
                        && left
                            .positions()
                            .iter()
                            .filter(|(code, _)| self.configured_stocks.contains_key(*code))
                            .map(|(code, position)| {
                                (
                                    code,
                                    position.qty(),
                                    position.sellable(),
                                    position.cost_price(),
                                )
                            })
                            .eq(right
                                .positions()
                                .iter()
                                .filter(|(code, _)| other.configured_stocks.contains_key(*code))
                                .map(|(code, position)| {
                                    (
                                        code,
                                        position.qty(),
                                        position.sellable(),
                                        position.cost_price(),
                                    )
                                }))
                },
            )
    }
}

impl Eq for DecisionResourceSnapshot {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DecisionPositionResources {
    total_qty: u64,
    sellable_before_reservation: u64,
    available_sell_qty: u64,
    cost_price: Option<Money>,
}

const EMPTY_POSITION: DecisionPositionResources = DecisionPositionResources {
    total_qty: 0,
    sellable_before_reservation: 0,
    available_sell_qty: 0,
    cost_price: None,
};

pub(super) fn plan_allocation(shadow: &mut TickShadowPlan) -> Result<(), StepFatal> {
    let resources = shadow.execute(|session| DecisionResourceSnapshot::seal(session))?;
    shadow.decision_resources = Some(resources);
    Ok(())
}

impl DecisionResourceSnapshot {
    pub(super) fn seal(session: &GameSession) -> Result<Self, StepFatal> {
        Self::seal_on(&session.read_view())
    }

    /// 读视图版本（prepare 链投机路径共用；读集：setup/stocks/markets/
    /// envelope_ledger 与 accounts，只读 cash/positions 等账务事实。
    /// view 可借用也可隔离；返回的资源对象必须独立保留封前 snapshot）。
    pub(super) fn seal_on(view: &SessionReadView<'_>) -> Result<Self, StepFatal> {
        view.compute.install(|| Self::seal_on_context(view))
    }

    fn seal_on_context(view: &SessionReadView<'_>) -> Result<Self, StepFatal> {
        let configured_stocks = view
            .setup
            .stocks
            .iter()
            .map(|stock| {
                let id = view.stocks.id(&stock.code.0).expect("配置股票必须已入目录");
                let price = view
                    .markets
                    .get(&id)
                    .ok_or_else(|| invariant("configured stock has no market"))?
                    .last_price();
                let price = view.observation_price(&id, price);
                Ok((id, price))
            })
            .collect::<Result<BTreeMap<_, _>, StepFatal>>()?;

        let reservations = view.envelope_ledger.live_reservations()?;

        view.accounts.validate_resources(
            view.compute,
            &configured_stocks,
            &reservations,
            |account_id, account| -> Result<(), StepFatal> {
                (|| {
                    let reserved = reservations.cash(account_id);
                    let available_cash = account.cash().sub(reserved).map_err(allocation_money)?;
                    if available_cash.cents() < 0 {
                        return Err(allocation_invariant(
                            "live buy reservation exceeds account cash",
                        ));
                    }

                    let mut equity = account.cash();
                    let reserved_for_account = reservations.get(account_id).map(|row| &row.sell);
                    for (stock, position) in account.positions() {
                        let Some(price) = configured_stocks.get(stock) else {
                            continue;
                        };
                        let total_qty = position.qty();
                        let sellable_before_reservation = account.sellable_qty(stock);
                        let reserved_shares = reserved_for_account
                            .and_then(|shares| shares.get(stock))
                            .copied()
                            .unwrap_or(0);
                        let available_sell_qty = sellable_before_reservation
                            .checked_sub(reserved_shares)
                            .ok_or_else(|| {
                                allocation_invariant(
                                    "live sell reservation exceeds sellable shares",
                                )
                            })?;
                        equity = equity
                            .add(price.mul_shares(total_qty).map_err(money)?)
                            .map_err(money)?;
                        let _ = available_sell_qty;
                        let _ = account.cost_price(stock);
                    }
                    if reserved_for_account.is_some_and(|shares| {
                        shares.iter().any(|(stock, qty)| {
                            *qty > 0
                                && configured_stocks.contains_key(stock)
                                && !account.positions().contains_key(stock)
                        })
                    }) {
                        return Err(allocation_invariant(
                            "live sell reservation exceeds sellable shares",
                        ));
                    }
                    let _ = equity;
                    Ok(())
                })()
            },
        )?;
        if reservations
            .iter()
            .any(|row| !view.accounts.contains_key(&row.account))
        {
            return Err(allocation_invariant(
                "envelope ledger references an unknown account",
            ));
        }
        // 上面已核对每个账户，包括零现金/零股份的行；此处继续按原顺序核对 StockId。
        if reservations.iter().any(|row| {
            row.sell
                .keys()
                .any(|stock| !configured_stocks.contains_key(stock))
        }) {
            return Err(allocation_invariant(
                "envelope ledger references an unknown account or stock",
            ));
        }
        Ok(Self {
            // 资源会跨越 view 的借用期，显式克隆 AccountBook 保持封前资源事实。
            accounts: view.accounts.as_ref().clone(),
            configured_stocks,
            reservations,
        })
    }

    pub fn raw_cash(&self, account: AccountId) -> Result<Money, StepFatal> {
        Ok(self.account(account)?.cash())
    }

    pub fn available_cash(&self, account: AccountId) -> Result<Money, StepFatal> {
        self.account(account)?
            .cash()
            .sub(self.reservations.cash(account))
            .map_err(allocation_money)
    }

    pub fn reserved_cash(&self, account: AccountId) -> Result<Money, StepFatal> {
        self.raw_cash(account)?
            .sub(self.available_cash(account)?)
            .map_err(money)
    }

    pub fn equity(&self, account: AccountId) -> Result<Money, StepFatal> {
        let account = self.account(account)?;
        account
            .positions()
            .iter()
            .try_fold(account.cash(), |equity, (code, position)| {
                let Some(price) = self.configured_stocks.get(code) else {
                    return Ok(equity);
                };
                equity
                    .add(price.mul_shares(position.qty()).map_err(money)?)
                    .map_err(money)
            })
    }

    pub fn total_held_qty(&self, account: AccountId, stock: &StockId) -> Result<u64, StepFatal> {
        Ok(self.position(account, stock)?.total_qty)
    }

    pub fn sellable_before_reservation(
        &self,
        account: AccountId,
        stock: &StockId,
    ) -> Result<u64, StepFatal> {
        Ok(self.position(account, stock)?.sellable_before_reservation)
    }

    pub fn available_sell_qty(
        &self,
        account: AccountId,
        stock: &StockId,
    ) -> Result<u64, StepFatal> {
        Ok(self.position(account, stock)?.available_sell_qty)
    }

    pub fn reserved_sell_qty(&self, account: AccountId, stock: &StockId) -> Result<u64, StepFatal> {
        self.sellable_before_reservation(account, stock)?
            .checked_sub(self.available_sell_qty(account, stock)?)
            .ok_or_else(|| invariant("available sell quantity exceeds sellable quantity"))
    }

    pub fn cost_price(
        &self,
        account: AccountId,
        stock: &StockId,
    ) -> Result<Option<Money>, StepFatal> {
        Ok(self.position(account, stock)?.cost_price)
    }

    fn account(&self, account: AccountId) -> Result<&crate::Account, StepFatal> {
        self.accounts
            .get(&account)
            .ok_or_else(|| invariant("unknown decision resource account"))
    }

    fn position(
        &self,
        account_id: AccountId,
        stock: &StockId,
    ) -> Result<DecisionPositionResources, StepFatal> {
        let account = self.account(account_id)?;
        if !self.configured_stocks.contains_key(stock) {
            return Err(invariant("unknown decision resource stock"));
        }
        let Some(position) = account.positions().get(stock) else {
            return Ok(EMPTY_POSITION);
        };
        let sellable_before_reservation = account.sellable_qty(stock);
        let reserved_shares = self
            .reservations
            .get(account_id)
            .and_then(|row| row.sell.get(stock))
            .copied()
            .unwrap_or(0);
        let available_sell_qty = sellable_before_reservation
            .checked_sub(reserved_shares)
            .ok_or_else(|| allocation_invariant("live sell reservation exceeds sellable shares"))?;
        Ok(DecisionPositionResources {
            total_qty: position.qty(),
            sellable_before_reservation,
            available_sell_qty,
            cost_price: account.cost_price(stock),
        })
    }
}

pub(super) fn allocation_money(error: crate::MoneyError) -> StepFatal {
    StepFatal::InvariantViolation {
        description: error.to_string(),
        location: "pipeline::decision_resources::allocation".to_owned(),
    }
}

pub(super) fn allocation_invariant(description: &str) -> StepFatal {
    StepFatal::InvariantViolation {
        description: description.to_owned(),
        location: "pipeline::decision_resources::allocation".to_owned(),
    }
}

fn money(error: crate::MoneyError) -> StepFatal {
    StepFatal::InvariantViolation {
        description: error.to_string(),
        location: "pipeline::decision_resources".to_owned(),
    }
}

fn invariant(description: &str) -> StepFatal {
    StepFatal::InvariantViolation {
        description: description.to_owned(),
        location: "pipeline::decision_resources".to_owned(),
    }
}
