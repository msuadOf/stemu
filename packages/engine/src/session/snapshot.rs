//! 构建完整快照、运行时快照与玩家可见快照载荷。
//! 序列化契约不变：字段名、serde 属性与 JSON 形状与抽出前逐字节一致。

use super::*;

/// 市场快照子结构（单股）。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct MarketSnap {
    /// 当前市值／观察价；除权后当日无成交时为参考价，原始成交价由 SaveMarketSnap 保留。
    pub last_price: Money,
    pub last_close: Money,
    pub best_bid: Option<Money>,
    pub best_ask: Option<Money>,
    /// 买盘深度（价高→低，每价聚合总量）。前端取前 N 档渲染五档盘口。
    #[serde(with = "super::js_safe_depth")]
    #[ts(type = "Array<[Money, number]>")]
    pub bids: Vec<(Money, u64)>,
    /// 卖盘深度（价低→高，每价聚合总量）。
    #[serde(with = "super::js_safe_depth")]
    #[ts(type = "Array<[Money, number]>")]
    pub asks: Vec<(Money, u64)>,
}

/// 持仓快照子结构（单只股票）。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct PositionSnap {
    pub qty: u32,
    pub t1_locked: u32,
    #[serde(with = "crate::money::cents_decimal")]
    #[ts(type = "string")]
    pub invested_cents: i64,
    #[serde(with = "crate::money::cents_decimal")]
    #[ts(type = "string")]
    pub recovered_cents: i64,
}

/// 账户快照子结构。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct AccountSnap {
    pub cash: Money,
    pub positions: BTreeMap<StockId, PositionSnap>,
    /// 已被当日全部未成交委托占用的资金。
    pub reserved_cash: Money,
    /// 已被当日未成交卖单占用的股数，按股票汇总。
    pub reserved_sell_qty: BTreeMap<StockId, u32>,
}

/// 完整玩家状态快照（首次连接/重连）。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct Snapshot {
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub seq: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub tick: u64,
    pub day: u32,
    pub phase: TradingPhase,
    pub mirror_origin: crate::RuntimeMirrorOrigin,
    pub markets: BTreeMap<StockId, MarketSnap>,
    pub accounts: BTreeMap<AccountId, AccountSnap>,
    /// Rust 引擎持有的已完成日 K；首次连接、重连与存档恢复均由快照同步。
    pub daily_candles: BTreeMap<StockId, Vec<DailyCandle>>,
    /// 当前交易日正在形成的日 K。
    pub active_daily_candles: BTreeMap<StockId, DailyCandle>,
    /// 宽基 ETF 实时参考净值（IOPV）与做市视图（未启用时缺席）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub etf_market: Option<crate::etf::EtfMarketView>,
    /// 平准基金（国家队）实时运行态视图（未启用时缺席）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stabilization_fund: Option<crate::etf::StabilizationFundView>,
    /// 当前交易日 tick 布局与次日预约状态（支持游戏内切换 tick 粒度）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub day_timing: Option<crate::SnapshotDayTiming>,
}

/// 单次 Snapshot 构建中，由全部在簿订单派生的资源预留总额。
#[derive(Default)]
struct LiveOrderReservations {
    reserved_cash: BTreeMap<AccountId, Money>,
    reserved_sell_qty: BTreeMap<AccountId, BTreeMap<StockId, u32>>,
}

#[cfg(test)]
thread_local! {
    static RESERVATION_RECORD_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl LiveOrderReservations {
    // 订单事实按原调用点逐项传入，避免增加仅用于参数打包的 DTO。
    #[allow(clippy::too_many_arguments)]
    fn record_order(
        &mut self,
        owner: AccountId,
        code: &StockId,
        side: Side,
        price: Money,
        remaining_qty: u32,
        filled_value: Money,
        config: &GameConfig,
    ) {
        #[cfg(test)]
        RESERVATION_RECORD_COUNT.with(|count| count.set(count.get() + 1));
        if side == Side::Sell {
            let reserved = self
                .reserved_sell_qty
                .entry(owner)
                .or_default()
                .entry(*code)
                .or_default();
            *reserved = reserved
                .checked_add(remaining_qty)
                .expect("validated live sell reservations cannot exceed u32 holdings");
        }
        let required = live_cash_reservation(config, side, price, remaining_qty, filled_value)
            .expect("validated live cash reservation must fit Money");
        let reserved = self.reserved_cash.entry(owner).or_default();
        *reserved = reserved
            .add(required)
            .expect("validated live cash reservations cannot exceed account cash");
    }

    fn take_for(&mut self, account: AccountId) -> (Money, BTreeMap<StockId, u32>) {
        (
            self.reserved_cash.remove(&account).unwrap_or(Money::ZERO),
            self.reserved_sell_qty.remove(&account).unwrap_or_default(),
        )
    }
}

impl GameSession {
    /// 完整状态快照（首次连/重连/存档）。
    ///
    /// 遍历 markets/accounts 取只读值快照：市场观察价/last_close/
    /// best_bid/best_ask；account 的 cash + positions（qty/t1_locked/
    /// invested_cents/recovered_cents）。snapshot 自身只读、不影响 session 状态。
    pub fn snapshot(&self) -> Snapshot {
        self.snapshot_inner(true, false)
    }

    /// 高频运行快照：刷新报价、账户、昨收与当前交易日累计，但不复制历史 K 线。
    /// 完整历史 K 线只在首次连接、重连和读档时通过 [`Self::snapshot`] 同步。
    pub fn runtime_snapshot(&self) -> Snapshot {
        self.snapshot_inner(false, false)
    }

    pub(super) fn snapshot_inner(
        &self,
        include_daily_candles: bool,
        include_npc_accounts: bool,
    ) -> Snapshot {
        let markets = self.snapshot_markets();
        let active_daily_candles = self.state.candle_book.active().clone();
        self.snapshot_from_market_data(
            include_daily_candles,
            include_npc_accounts,
            markets,
            active_daily_candles,
        )
    }

    fn snapshot_markets(&self) -> BTreeMap<StockId, MarketSnap> {
        let runtime_mirrored = !self.state.desk_book_mirror.is_empty();
        let public_policy = pipeline::phase::PhasePolicy::capture(self);
        if runtime_mirrored {
            self.state
                .desk_book_mirror
                .iter()
                .map(|(code, mirror)| {
                    let public = project_mirror_public_book(self.runtime_mirror_phase(), mirror);
                    let last_close = self
                        .state
                        .markets
                        .get(code)
                        .map(|m| m.last_close())
                        .unwrap_or(mirror.last_price);
                    (
                        *code,
                        MarketSnap {
                            last_price: self.observation_price(code, mirror.last_price),
                            last_close,
                            best_bid: public.best_bid,
                            best_ask: public.best_ask,
                            bids: public.bids,
                            asks: public.asks,
                        },
                    )
                })
                .collect()
        } else {
            self.state
                .markets
                .iter()
                .map(|(code, m)| {
                    let public = public_policy.project_public_book(m);
                    (
                        *code,
                        MarketSnap {
                            last_price: self.observation_price(code, m.last_price()),
                            last_close: m.last_close(),
                            best_bid: public.best_bid,
                            best_ask: public.best_ask,
                            bids: public.bids,
                            asks: public.asks,
                        },
                    )
                })
                .collect()
        }
    }

    pub(in crate::session) fn snapshot_from_market_data(
        &self,
        include_daily_candles: bool,
        include_npc_accounts: bool,
        markets: BTreeMap<StockId, MarketSnap>,
        active_daily_candles: BTreeMap<StockId, DailyCandle>,
    ) -> Snapshot {
        let runtime_mirrored = !self.state.desk_book_mirror.is_empty();
        let mut reservations = LiveOrderReservations::default();
        if runtime_mirrored {
            // D5 attention：desk 簿镜像承载（runtime 形态——公开面/预留
            // 从镜像算；A 股竞价可见性门禁的相位+截点过滤）。
            for (code, mirror) in &self.state.desk_book_mirror {
                for (owner, side, price, qty, _serial, filled_value, _fq) in &mirror.orders {
                    if !include_npc_accounts && *owner != AccountId(0) {
                        continue;
                    }
                    reservations.record_order(
                        *owner,
                        code,
                        *side,
                        *price,
                        *qty,
                        crate::Money::from_cents(*filled_value),
                        &self.state.setup.config,
                    );
                }
            }
        } else {
            for (code, market) in &self.state.markets {
                for order in market
                    .resting_order_refs()
                    .filter(|order| include_npc_accounts || order.owner == AccountId(0))
                {
                    reservations.record_order(
                        order.owner,
                        code,
                        order.side,
                        order.price,
                        order.qty,
                        order.filled_value,
                        &self.state.setup.config,
                    );
                }
            }
        }
        // 高频 protocol 只发布经济成员账户（B3 远程登录前=仅账户 0 的单人
        // 优化；多成员市场=账户 0 ∪ 市场成员账户——NPC 账户仍不发）。
        // 直接查找，避免每帧扫描全部 NPC 账户。
        let player = AccountId(0);
        let selected_accounts: Box<dyn Iterator<Item = (&AccountId, &Account)> + '_> =
            if include_npc_accounts {
                Box::new(self.state.accounts.iter())
            } else {
                // 成员名册（BTreeMap<OpaqueSubjectId, MarketMembership>）的
                // 账户值即发布集；单人局退化为 {local-owner→0}（与旧单人
                // 优化等价——恰好只含账户 0）。
                let member_accounts: std::collections::BTreeSet<AccountId> = self
                    .state
                    .memberships
                    .members
                    .values()
                    .map(|member| member.account_id)
                    .collect();
                Box::new(
                    self.state
                        .accounts
                        .iter()
                        .filter(move |(id, _)| member_accounts.contains(id) || **id == player),
                )
            };
        let accounts = selected_accounts
            .map(|(id, a)| {
                let (reserved_cash, reserved_sell_qty) = reservations.take_for(*id);
                (
                    *id,
                    AccountSnap {
                        cash: a.cash(),
                        positions: a
                            .positions()
                            .iter()
                            .map(|(c, p)| {
                                (
                                    *c,
                                    PositionSnap {
                                        qty: p.qty(),
                                        t1_locked: p.t1_locked(),
                                        invested_cents: p.invested_cents(),
                                        recovered_cents: p.recovered_cents(),
                                    },
                                )
                            })
                            .collect(),
                        reserved_cash,
                        reserved_sell_qty,
                    },
                )
            })
            .collect();
        Snapshot {
            seq: self.state.seq,
            tick: self.state.tick,
            day: self.state.day,
            phase: self.phase(),
            mirror_origin: self.runtime_mirror_origin(),
            markets,
            accounts,
            daily_candles: if include_daily_candles {
                self.state
                    .candle_book
                    .histories()
                    .iter()
                    .map(|(code, history)| (*code, history.iter().cloned().collect()))
                    .collect()
            } else {
                BTreeMap::new()
            },
            // 当前交易日累计很小且是 UI 权威统计来源；成交/竞价完成等低频状态
            // 快照必须携带它，不能迫使客户端从可压缩逐笔流重算。
            active_daily_candles,
            etf_market: self.build_etf_and_stabilization_views().0,
            stabilization_fund: self.build_etf_and_stabilization_views().1,
            day_timing: Some(self.snapshot_day_timing()),
        }
    }
}

/// D5 attention：镜像公开投影（desk 簿镜像+相位/截点门禁——与 desk
/// build_public 的公开面同式：CallAuction 公开簿空、ClosingAuction 揭示
/// 截点前老单、PreOpen/Continuous 全簿）。
pub(super) fn project_mirror_public_book(
    phase: crate::TradingPhase,
    mirror: &super::DeskBookMirror,
) -> pipeline::phase::PublicBookProjection {
    #[cfg(test)]
    super::runtime_mirror::record_full_public_book_aggregation_for_test();
    use std::collections::BTreeMap;
    let cutoff = mirror.public_cutoff_serial;
    #[allow(clippy::type_complexity)]
    let visible: Box<
        dyn Iterator<
            Item = &(
                crate::AccountId,
                crate::Side,
                crate::Money,
                u32,
                u64,
                i64,
                u32,
            ),
        >,
    > = match phase {
        crate::TradingPhase::CallAuction => Box::new(std::iter::empty()),
        crate::TradingPhase::ClosingAuction => {
            Box::new(mirror.orders.iter().filter(|(_, _, _, _, serial, _, _)| {
                crate::runtime::group::desk_order_serial(*serial) < cutoff
            }))
        }
        crate::TradingPhase::PreOpen | crate::TradingPhase::Continuous => {
            Box::new(mirror.orders.iter())
        }
    };
    let mut bids: BTreeMap<crate::Money, u64> = BTreeMap::new();
    let mut asks: BTreeMap<crate::Money, u64> = BTreeMap::new();
    for (_, side, price, qty, _, _, _) in visible {
        let level = match side {
            crate::Side::Buy => &mut bids,
            crate::Side::Sell => &mut asks,
        };
        *level.entry(*price).or_default() += u64::from(*qty);
    }
    let bids: Vec<(crate::Money, u64)> = bids.into_iter().rev().collect();
    let asks: Vec<(crate::Money, u64)> = asks.into_iter().collect();
    pipeline::phase::PublicBookProjection {
        best_bid: bids.first().map(|(price, _)| *price),
        best_ask: asks.first().map(|(price, _)| *price),
        bids,
        asks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_mirror_visibility_compares_local_serial_for_second_stock() {
        let mirror = super::super::DeskBookMirror {
            orders: vec![
                (
                    AccountId(1),
                    Side::Buy,
                    Money::from_cents(900),
                    100,
                    (1_u64 << 32) | 7,
                    0,
                    0,
                ),
                (
                    AccountId(2),
                    Side::Buy,
                    Money::from_cents(900),
                    200,
                    (1_u64 << 32) | 9,
                    0,
                    0,
                ),
            ],
            last_price: Money::from_cents(1_000),
            public_cutoff_serial: 8,
            next_serial: 10,
        };
        let closing = project_mirror_public_book(TradingPhase::ClosingAuction, &mirror);
        assert_eq!(closing.bids, vec![(Money::from_cents(900), 100)]);
        let continuous = project_mirror_public_book(TradingPhase::Continuous, &mirror);
        assert_eq!(continuous.bids, vec![(Money::from_cents(900), 300)]);
    }

    #[test]
    fn public_mirror_projection_preserves_all_seven_price_levels() {
        let mirror = super::super::DeskBookMirror {
            orders: (0..7_u64)
                .map(|level| {
                    (
                        AccountId(level + 1),
                        Side::Buy,
                        Money::from_cents(900 - level as i64),
                        100,
                        (1_u64 << 32) | (level + 1),
                        0,
                        0,
                    )
                })
                .collect(),
            last_price: Money::from_cents(1_000),
            public_cutoff_serial: 10,
            next_serial: 8,
        };
        let projection = project_mirror_public_book(TradingPhase::Continuous, &mirror);
        assert_eq!(
            projection.bids,
            (0..7_u64)
                .map(|level| (Money::from_cents(900 - level as i64), 100))
                .collect::<Vec<_>>(),
            "内部与 candidate public projection 保留完整档位，不截为五档"
        );
    }

    #[test]
    fn player_snapshot_projects_only_player_reservations_but_full_snapshot_keeps_npcs() {
        let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
        setup.npcs.inst_count = 1;
        let mut session = GameSession::new(setup, 42).unwrap();
        let code = session.stock_id("600888").unwrap();
        for owner in [AccountId(0), AccountId(1)] {
            session
                .state
                .markets
                .get_mut(&code)
                .unwrap()
                .place(Order {
                    id: OrderId(owner.0 + 1),
                    owner,
                    side: Side::Buy,
                    price: Money::from_cents(900),
                    qty: 100,
                    original_qty: 100,
                    filled_qty: 0,
                    filled_value: Money::ZERO,
                    seq: owner.0 + 1,
                })
                .unwrap();
            session
                .fixture_append_auction_orders(
                    code,
                    vec![AuctionOrderSnap {
                        order_id: owner.0 + 3,
                        owner,
                        side: Side::Sell,
                        limit: Money::from_cents(1100),
                        qty: 200,
                    }],
                )
                .unwrap();
        }
        RESERVATION_RECORD_COUNT.with(|count| count.set(0));
        let player = session.runtime_snapshot();
        assert_eq!(
            RESERVATION_RECORD_COUNT.with(|count| count.get()),
            2,
            "只发布玩家账户时，不应计算并分配 NPC 的资源预留"
        );
        RESERVATION_RECORD_COUNT.with(|count| count.set(0));
        let full = session.snapshot_inner(false, true);
        assert_eq!(RESERVATION_RECORD_COUNT.with(|count| count.get()), 4);
        assert_eq!(player.accounts.len(), 1);
        for owner in [AccountId(0), AccountId(1)] {
            assert_eq!(
                full.accounts[&owner].reserved_cash,
                Money::from_cents(90_501)
            );
            assert_eq!(full.accounts[&owner].reserved_sell_qty[&code], 200);
        }
        assert_eq!(
            serde_json::to_value(&player.accounts[&AccountId(0)]).unwrap(),
            serde_json::to_value(&full.accounts[&AccountId(0)]).unwrap()
        );
    }

    #[test]
    fn snapshot_from_market_data_matches_public_snapshot_paths() {
        let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
        setup.npcs.inst_count = 0;
        let mut session = GameSession::new(setup, 42).unwrap();
        let code = session.stock_id("600888").unwrap();
        session
            .state
            .markets
            .get_mut(&code)
            .unwrap()
            .place(Order {
                id: OrderId(1),
                owner: AccountId(0),
                side: Side::Buy,
                price: Money::from_cents(900),
                qty: 100,
                original_qty: 100,
                filled_qty: 0,
                filled_value: Money::ZERO,
                seq: 1,
            })
            .unwrap();
        session
            .fixture_append_auction_orders(
                code,
                vec![AuctionOrderSnap {
                    order_id: 2,
                    owner: AccountId(0),
                    side: Side::Sell,
                    limit: Money::from_cents(1_100),
                    qty: 200,
                }],
            )
            .unwrap();

        let runtime = session.runtime_snapshot();
        RESERVATION_RECORD_COUNT.with(|count| count.set(0));
        let runtime_from_parts = session.snapshot_from_market_data(
            false,
            false,
            runtime.markets.clone(),
            runtime.active_daily_candles.clone(),
        );
        assert_eq!(
            RESERVATION_RECORD_COUNT.with(|count| count.get()),
            2,
            "内部构造函数仍须扫描连续与竞价订单预留"
        );
        assert_eq!(runtime_from_parts, runtime);

        let full = session.snapshot_inner(true, true);
        let full_from_parts = session.snapshot_from_market_data(
            true,
            true,
            full.markets.clone(),
            full.active_daily_candles.clone(),
        );
        assert_eq!(full_from_parts, full);
    }

    #[test]
    fn snapshot_reservations_combine_continuous_auction_and_partial_orders() {
        let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
        setup.npcs.inst_count = 0;
        let mut second = setup.stocks[0].clone();
        second.code = StockCode("600889".to_owned());
        setup.stocks.push(second);
        let mut session = GameSession::new(setup, 42).unwrap();
        let first = session.stock_id("600888").unwrap();
        let second = session.stock_id("600889").unwrap();
        let owner = AccountId(0);
        for (code, id, side, price, qty, filled_qty, filled_value) in [
            (&first, 1, Side::Buy, 900, 150, 50, 45_000),
            (&first, 2, Side::Sell, 1_100, 30, 70, 77_000),
            (&second, 3, Side::Sell, 1_100, 200, 0, 0),
        ] {
            session
                .state
                .markets
                .get_mut(code)
                .unwrap()
                .place(Order {
                    id: OrderId(id),
                    side,
                    price: Money::from_cents(price),
                    qty,
                    original_qty: qty + filled_qty,
                    filled_qty,
                    filled_value: Money::from_cents(filled_value),
                    owner,
                    seq: id,
                })
                .unwrap();
        }
        for (code, id, side, qty) in [
            (&first, 4, Side::Sell, 70),
            (&second, 5, Side::Sell, 100),
            (&second, 6, Side::Buy, 100),
        ] {
            session
                .fixture_append_auction_orders(
                    *code,
                    vec![AuctionOrderSnap {
                        order_id: id,
                        owner,
                        side,
                        limit: Money::from_cents(1_000),
                        qty,
                    }],
                )
                .unwrap();
        }
        let snapshot = session.runtime_snapshot();
        let account = &snapshot.accounts[&owner];
        // 部分买单只预留剩余成交额及累计费用增量；未成交买单仍收首笔佣金下限。
        assert_eq!(account.reserved_cash, Money::from_cents(235_503));
        assert_eq!(
            account.reserved_sell_qty,
            BTreeMap::from([(first, 100), (second, 300)])
        );
        assert!(snapshot.daily_candles.is_empty());
        assert_eq!(
            session.runtime_snapshot().accounts[&owner].reserved_cash,
            account.reserved_cash
        );
    }

    #[test]
    fn live_order_reservations_take_is_isolated_and_empty_accounts_have_zero() {
        let config = GameConfig::proposed_defaults();
        let code = StockId(0);
        let mut reservations = LiveOrderReservations::default();
        reservations.record_order(
            AccountId(1),
            &code,
            Side::Buy,
            Money::from_cents(1_000),
            100,
            Money::ZERO,
            &config,
        );
        reservations.record_order(
            AccountId(2),
            &code,
            Side::Sell,
            Money::from_cents(1_000),
            200,
            Money::ZERO,
            &config,
        );
        assert_eq!(
            reservations.take_for(AccountId(0)),
            (Money::ZERO, BTreeMap::new())
        );
        assert_eq!(
            reservations.take_for(AccountId(1)),
            (Money::from_cents(100_501), BTreeMap::new())
        );
        assert_eq!(
            reservations.take_for(AccountId(2)),
            (Money::ZERO, BTreeMap::from([(code, 200)]))
        );
        assert_eq!(
            reservations.take_for(AccountId(1)),
            (Money::ZERO, BTreeMap::new())
        );
    }

    #[test]
    #[should_panic(expected = "validated live sell reservations cannot exceed u32 holdings")]
    fn live_order_reservations_sell_overflow_is_explicit() {
        let config = GameConfig::proposed_defaults();
        let code = StockId(0);
        let mut reservations = LiveOrderReservations::default();
        for qty in [u32::MAX, 1] {
            reservations.record_order(
                AccountId(0),
                &code,
                Side::Sell,
                Money::from_cents(1),
                qty,
                Money::ZERO,
                &config,
            );
        }
    }

    #[test]
    #[should_panic(expected = "validated live cash reservations cannot exceed account cash")]
    fn live_order_reservations_cash_overflow_is_explicit() {
        let mut config = GameConfig::proposed_defaults();
        config.commission_rate = 0.0;
        config.commission_min = Money::ZERO;
        let code = StockId(0);
        let mut reservations = LiveOrderReservations::default();
        for _ in 0..2 {
            reservations.record_order(
                AccountId(0),
                &code,
                Side::Buy,
                Money::from_cents(i64::MAX / 2 + 1),
                1,
                Money::ZERO,
                &config,
            );
        }
    }
}
