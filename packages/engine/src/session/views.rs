//! 构建市场视图与散户行为、风险观察的策略输入。

use super::*;
use crate::compute::parallel::*;

use super::pipeline::npc_split::SessionReadView;

/// 生效除权后尚无当日成交时，以参考价观察；不改写原始 last_price 或历史序列。
pub(super) fn capital_observation_price(
    actions: Option<&SessionCorporateActions>,
    date: crate::calendar::CivilDate,
    code: &str,
    active: Option<&DailyCandle>,
    last_close: Money,
    last_trade: Money,
) -> Money {
    let capital_applied = actions.is_some_and(|actions| {
        actions
            .applied_ex_reference_groups
            .iter()
            .any(|group| group.stock.0 == code && group.date <= date)
    });
    let traded_today = active.is_some_and(|candle| {
        candle.time == super::candles::candle_date_time(date) && candle.volume > 0
    });
    if capital_applied && !traded_today {
        last_close
    } else {
        last_trade
    }
}

impl SessionReadView<'_> {
    pub(in crate::session) fn observation_price(&self, code: &StockId, last_trade: Money) -> Money {
        capital_observation_price(
            self.corporate_actions,
            self.civil_date(),
            self.stocks.code(*code).expect("观察证券必须在目录"),
            self.candle_book.active().get(code),
            self.markets
                .get(code)
                .expect("观察证券必须有市场")
                .last_close(),
            last_trade,
        )
    }
}

/// build_market_view 的读视图版本：只消费 view 字段，行为与 GameSession 同名方法逐行同源。
pub(in crate::session) fn build_market_view_on(view: &SessionReadView) -> MarketView {
    let public_policy = pipeline::phase::PhasePolicy::capture_on(view);
    let apply_price_cage =
        view.phase() == TradingPhase::Continuous && view.setup.config.price_cage_enabled;
    // D5 attention：runtime 形态——遍历面=desk 镜像键集（session
    // markets 恒空簿；market 读面（价格笼子等）经 Option 兜底）。
    let runtime_mirrored = !view.desk_book_mirror.is_empty();
    let mirror_ref = view.desk_book_mirror;
    let stocks = view.compute.parallel(|| {
        (if runtime_mirrored {
            mirror_ref
                .keys()
                .map(|code| (code, None))
                .collect::<Vec<(&StockId, Option<&crate::Market>)>>()
        } else {
            view.markets
                .iter()
                .map(|(code, m)| (code, Some(m)))
                .collect::<Vec<(&StockId, Option<&crate::Market>)>>()
        })
        .into_par_iter()
        .map(|(code, m)| {
            let hist: Vec<Money> = view
                .price_history
                .get(code)
                .map(|d| d.iter().copied().collect())
                .expect("every market must have a price-history queue");
            let completed_minute_prices: Vec<Money> = view
                .market_minute_closes
                .get(code)
                .expect("every market must have canonical minute history")
                .iter()
                .map(|sample| sample.close)
                .collect();
            let historical = view
                .candle_book
                .histories()
                .get(code)
                .expect("every market must have authoritative daily candles");
            let sample_count = historical.len().min(20);
            let average_daily_volume = if sample_count == 0 {
                0.0
            } else {
                historical
                    .iter_rev()
                    .take(sample_count)
                    .map(|candle| candle.volume as f64)
                    .sum::<f64>()
                    / sample_count as f64
            };
            let current_volume = view
                .candle_book
                .active()
                .get(code)
                .map_or(0, |candle| candle.volume) as f64;
            let elapsed_fraction = intraday_expected_volume_fraction(
                view.tick % view.setup.ticks_per_day + 1,
                view.setup.ticks_per_day,
                view.setup.auction_ticks,
            );
            let expected_volume = average_daily_volume * elapsed_fraction;
            let relative_volume = if expected_volume > 0.0 {
                current_volume / expected_volume
            } else {
                0.0
            };
            // D5 attention：runtime 形态（desk 镜像在位）——公开面/
            // 最新价自镜像（相位+截点门禁；session market 恒空簿）。
            let (public, mirror_last) = match view.desk_book_mirror.get(code) {
                Some(mirror) => (
                    super::snapshot::project_mirror_public_book(view.phase(), mirror),
                    Some(mirror.last_price),
                ),
                None => {
                    let m = m.expect("旧管线形态必持市场");
                    (public_policy.project_public_book(m), None)
                }
            };
            let bid_volume: u64 = public
                .bids
                .iter()
                .take(5)
                .map(|(_, quantity)| *quantity)
                .sum();
            let ask_volume: u64 = public
                .asks
                .iter()
                .take(5)
                .map(|(_, quantity)| *quantity)
                .sum();
            let depth_total = bid_volume.saturating_add(ask_volume);
            let order_book_imbalance = if depth_total == 0 {
                0.0
            } else {
                (bid_volume as f64 - ask_volume as f64) / depth_total as f64
            };
            let market_ref = m.or_else(|| view.markets.get(code));
            let daily_upper_limit = market_ref.map_or_else(
                || bound_fallback(mirror_last),
                |mm| {
                    mm.up_stop().unwrap_or_else(|error| {
                        panic!(
                            "daily upper limit observation failed for {}: {error}",
                            code.0
                        )
                    })
                },
            );
            let daily_lower_limit = market_ref.map_or_else(
                || bound_fallback_floor(mirror_last),
                |mm| {
                    mm.down_stop().unwrap_or_else(|error| {
                        panic!(
                            "daily lower limit observation failed for {}: {error}",
                            code.0
                        )
                    })
                },
            );
            let bid_top_qty = public.bids.first().map_or(0, |(_, quantity)| *quantity);
            let ask_top_qty = public.asks.first().map_or(0, |(_, quantity)| *quantity);
            let limit_seal_ratio = crate::strategy::compute_limit_seal_ratio(
                public.best_bid,
                public.best_ask,
                bid_top_qty,
                ask_top_qty,
                daily_upper_limit,
                daily_lower_limit,
                average_daily_volume.max(current_volume),
            );
            (
                *code,
                StockView {
                    best_bid: public.best_bid,
                    best_ask: public.best_ask,
                    last_price: view.observation_price(
                        code,
                        mirror_last.unwrap_or_else(|| m.expect("旧管线形态必持市场").last_price()),
                    ),
                    daily_upper_limit,
                    daily_lower_limit,
                    max_buy_price: m.map_or_else(
                        || bound_fallback(mirror_last),
                        |mm| {
                            mm.limit_order_price_bound(Side::Buy, apply_price_cage)
                                .unwrap_or_else(|error| {
                                    panic!("buy limit observation failed for {}: {error}", code.0)
                                })
                        },
                    ),
                    min_sell_price: m.map_or_else(
                        || bound_fallback_floor(mirror_last),
                        |mm| {
                            mm.limit_order_price_bound(Side::Sell, apply_price_cage)
                                .unwrap_or_else(|error| {
                                    panic!("sell limit observation failed for {}: {error}", code.0)
                                })
                        },
                    ),
                    recent_prices: hist,
                    recent_market_minute_prices: completed_minute_prices,
                    relative_volume,
                    order_book_imbalance,
                    limit_seal_ratio,
                },
            )
        })
        .collect()
    });
    MarketView {
        stocks,
        tick: view.tick,
        market_minute: view.current_market_minute(),
    }
}

/// market_price_path_observations 的读视图版本（与 GameSession 同名方法逐行同源）。
pub(in crate::session) fn market_price_path_observations_on(
    view: &SessionReadView,
) -> Result<BTreeMap<StockId, PricePathObservation>, ObservationError> {
    let codes = view.markets.keys().collect::<Vec<_>>();
    let results = view.compute.parallel(|| {
        codes
            .par_iter()
            .map(|code| {
                let code = *code;
                let minutes = view
                    .market_minute_closes
                    .get(code)
                    .expect("every market must have canonical minute history");
                let retained_daily = view
                    .candle_book
                    .histories()
                    .get(code)
                    .expect("every market must have authoritative daily candles");
                // 行为窗口最长 250 个已完成交易日；长局不能在每个观察 tick
                // 重复制和重校验数千日历史。绝对交易日序号仍被保留。
                let daily = retained_behavior_daily_closes_history(retained_daily);
                let current_day_open = view
                    .candle_book
                    .active()
                    .get(code)
                    .filter(|candle| candle.volume > 0)
                    .map(|candle| candle.open);
                build_price_path_observation(minutes, &daily, current_day_open)
                    .map(|observation| (*code, observation))
            })
            .collect::<Vec<_>>()
    });
    results.into_iter().collect()
}

impl GameSession {
    /// 构建公共市场视图（所有决策者同构输入；不存在按账户身份授予的隐藏信息）。
    ///
    /// 遍历所有 markets，每股取 best_bid/best_ask/last_price，并把 tick 级 `price_history`
    /// 与已完成的标准交易分钟收盘分别拷入视图。游资趋势只读取后者，因此宿主 tick
    /// 密度不会改变其观察时间跨度。产 owned [`MarketView`]（不持 `&self` 借用），便于
    /// 随后安全地 `self.state.accounts.get_mut`。
    pub(super) fn observation_price(&self, code: &StockId, last_trade: Money) -> Money {
        capital_observation_price(
            self.corporate_actions(),
            self.civil_date(),
            self.state.stocks.code(*code).expect("观察证券必须在目录"),
            self.state.candle_book.active().get(code),
            self.state
                .markets
                .get(code)
                .expect("观察证券必须有市场")
                .last_close(),
            last_trade,
        )
    }

    pub(super) fn build_market_view(&self) -> MarketView {
        build_market_view_on(&self.read_view())
    }

    /// 按当前权威分钟序列与已完成日 K 构造每股公共价格路径观测。
    ///
    /// 该函数不消耗 RNG、不改变会话，也不读取宿主墙钟或 UI/Publisher 状态。
    pub fn market_price_path_observations(
        &self,
    ) -> Result<BTreeMap<StockId, PricePathObservation>, ObservationError> {
        market_price_path_observations_on(&self.read_view())
    }

    #[cfg(test)]
    pub(super) fn behavior_market_observation(&self) -> BehaviorMarketObservation {
        let price_paths = self
            .market_price_path_observations()
            .expect("validated authoritative histories must produce behavior observations");
        let thirty_minute_returns = price_paths
            .iter()
            .map(|(code, path)| (*code, path.thirty_minute.return_ratio))
            .collect();
        let thirty_minute_market = build_equal_weight_market_observation(&thirty_minute_returns)
            .expect("validated market returns must produce equal-weight market observation");
        BehaviorMarketObservation {
            price_paths,
            thirty_minute_market,
        }
    }

    #[cfg(test)]
    pub(super) fn account_risk_observations_for(
        &self,
        ids: &[AccountId],
    ) -> BTreeMap<AccountId, AccountRiskObservation> {
        ids.iter()
            .filter_map(|id| {
                let account = self
                    .state
                    .accounts
                    .get(id)
                    .expect("risk observations may only be built for existing accounts");
                if account.kind() != AccountKind::Retail {
                    return None;
                }
                let positions = account
                    .positions()
                    .iter()
                    .map(|(code, position)| {
                        let last_price = self
                            .state
                            .markets
                            .get(code)
                            .unwrap_or_else(|| {
                                panic!("account {} holds unknown stock {}", id.0, code.0)
                            })
                            .last_price();
                        (
                            *code,
                            RiskPositionInput {
                                qty: position.qty(),
                                // 已实现盈利可能使剩余持仓的净成本降到零或以下；此时成本
                                // 收益率没有合法正分母，按 ADR-0011 显式记为不可用。
                                cost_price: position.cost_price().filter(|price| price.cents() > 0),
                                last_price,
                                peak_price_since_entry: self
                                    .state
                                    .retail_experience
                                    .get(id)
                                    .and_then(|experience| experience.stocks.get(code))
                                    .and_then(|stock| stock.peak_price_since_entry),
                            },
                        )
                    })
                    .collect();
                let experience = self.state.retail_experience.get(id).unwrap_or_else(|| {
                    panic!("retail account {} is missing experience state", id.0)
                });
                let risk = build_account_risk_observation(
                    account.cash(),
                    &positions,
                    experience.reference_equity,
                    experience.peak_equity,
                )
                .unwrap_or_else(|error| {
                    panic!("account {} risk observation failed: {error}", id.0)
                });
                Some((*id, risk))
            })
            .collect()
    }
}

/// D5 attention：runtime 镜像形态的价格带兜底（market 缺位时的观察面
/// 近似——测试与决策的笼子断言面不涉及；desk 广播带精确值待后续投影）。
fn bound_fallback(last: Option<Money>) -> Money {
    let last = last.unwrap_or(Money::from_cents(1));
    Money::from_cents((last.cents() * 11 / 10).max(1))
}

fn bound_fallback_floor(last: Option<Money>) -> Money {
    let last = last.unwrap_or(Money::from_cents(1));
    Money::from_cents((last.cents() * 9 / 10).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn market_view_exposes_observed_legal_active_prices_for_the_current_phase() {
        for (auction_ticks, cage_enabled, expected_buy, expected_sell) in [
            (0, true, 1_020, 980),
            (0, false, 1_100, 900),
            (4, true, 1_100, 900),
            (4, false, 1_100, 900),
        ] {
            let mut setup = crate::session::npc_working_quote_tests::quote_setup(auction_ticks);
            setup.config.price_cage_enabled = cage_enabled;
            let session = GameSession::new(setup, 42).unwrap();
            let view = session.build_market_view();
            let stock = &view.stocks[&StockId(0)];
            assert_eq!(stock.max_buy_price, Money::from_cents(expected_buy));
            assert_eq!(stock.min_sell_price, Money::from_cents(expected_sell));
        }
    }

    #[test]
    fn market_observations_are_identical_with_one_or_four_workers() {
        let session = GameSession::new(
            crate::session::npc_working_quote_tests::two_stock_quote_setup(),
            42,
        )
        .unwrap();
        let observe = |workers| {
            crate::compute::ComputeContext::from_workers(workers).install(|| {
                (
                    serde_json::to_value(session.build_market_view()).unwrap(),
                    session.market_price_path_observations().unwrap(),
                )
            })
        };

        assert_eq!(observe(1), observe(4));
    }

    #[test]
    fn parallel_price_paths_report_the_first_stock_error_in_code_order() {
        let mut session = GameSession::new(
            crate::session::npc_working_quote_tests::two_stock_quote_setup(),
            42,
        )
        .unwrap();
        let codes = session.state.markets.keys().cloned().collect::<Vec<_>>();
        assert_eq!(codes.len(), 2);
        session.state.market_minute_closes.insert(
            codes[0],
            vec![
                MarketMinuteClose {
                    absolute_trading_minute: 1,
                    close: Money::from_cents(1_000),
                },
                MarketMinuteClose {
                    absolute_trading_minute: 1,
                    close: Money::from_cents(1_000),
                },
            ],
        );
        session.state.market_minute_closes.insert(
            codes[1],
            vec![MarketMinuteClose {
                absolute_trading_minute: 0,
                close: Money::ZERO,
            }],
        );

        for workers in [1, 4] {
            let error = crate::compute::ComputeContext::from_workers(workers)
                .install(|| session.market_price_path_observations().unwrap_err());
            assert!(matches!(
                error,
                ObservationError::NonIncreasingMinute {
                    previous: 1,
                    current: 1
                }
            ));
        }
    }

    #[test]
    fn multi_day_emergent_microstructure_metrics() {
        let mut setup = crate::session::npc_working_quote_tests::two_stock_quote_setup();
        for stock in &mut setup.stocks {
            stock.float_shares = 500_000;
        }
        setup.config.price_cage_enabled = false;
        setup.config.starting_cash = Money::from_cents(200_000_000);
        setup.npcs.retail_count = 24;
        setup.npcs.inst_count = 8;
        setup.npcs.hot_count = 6;
        setup.ticks_per_day = 20;
        setup.auction_ticks = 2;
        setup.closing_auction_ticks = 1;
        setup.strategy_params.retail.arrival_rate = 0.65;
        setup.strategy_params.retail.order_size_mean = 300;
        setup.strategy_params.retail.chase_prob = 0.55;
        setup.strategy_params.inst.margin = 0.04;
        setup.strategy_params.inst.order_size = 500;
        setup.strategy_params.hot.lookback = 3;
        setup.strategy_params.hot.trend_threshold = 0.015;
        setup.strategy_params.hot.order_size = 500;

        let mut session = GameSession::new(setup, 2026).unwrap();
        let initial_candle_lens: BTreeMap<StockId, usize> = session
            .state
            .candle_book
            .histories()
            .iter()
            .map(|(code, h)| (*code, h.len()))
            .collect();
        let days = 10_u64;
        let ticks_per_day = session.state.setup.ticks_per_day;
        let mut sealed_ticks = 0_u64;
        let mut sealed_volume = 0_u64;
        let mut sealed_by_kind: BTreeMap<String, u64> = BTreeMap::new();
        let mut normal_ticks = 0_u64;
        let mut normal_volume = 0_u64;

        let mut completed_trading_days = 0_u64;
        while completed_trading_days < days {
            let today = session.civil_date();
            let next_trading = session
                .civil_clock()
                .calendar()
                .next_trading_day(crate::calendar::CalendarExchange::Sse, today)
                .unwrap();
            for day_tick in 0..ticks_per_day {
                // 第 3 日盘中模拟一笔大单封死涨停，量化检验真实订单簿中“涨停厚封单缩量惜售”涌现效果。
                if completed_trading_days == 2 && day_tick == 5 {
                    let code0 = StockId(0);
                    let upper = session.build_market_view().stocks[&code0].daily_upper_limit;
                    session
                        .enqueue_player_intent(
                            AccountId(0),
                            Intent::PlaceLimit {
                                code: code0,
                                side: Side::Buy,
                                price: LimitPrice::Fixed(upper),
                                qty: 50_000,
                            },
                        )
                        .expect("玩家大单封板意图应被受理");
                }
                let is_continuous = session.phase() == TradingPhase::Continuous;
                let pre_view = session.build_market_view();
                let events = session.step().unwrap();
                if is_continuous {
                    let mut tick_vol: BTreeMap<StockId, u64> = BTreeMap::new();
                    for event in &events {
                        if let Event::Trade {
                            code,
                            qty,
                            maker,
                            taker,
                            ..
                        } = event
                        {
                            *tick_vol.entry(*code).or_default() += *qty;
                            if let Some(sv) = pre_view.stocks.get(code) {
                                if (sv.is_sealed_upper_limit() || sv.is_sealed_lower_limit())
                                    && sv.effective_limit_seal_ratio() >= 0.15
                                {
                                    let counterparty = if *maker == AccountId(0) {
                                        *taker
                                    } else {
                                        *maker
                                    };
                                    let kind = format!(
                                        "{:?}",
                                        session.account(counterparty).unwrap().kind()
                                    );
                                    *sealed_by_kind.entry(kind).or_default() += *qty;
                                }
                            }
                        }
                    }
                    for (code, sv) in &pre_view.stocks {
                        let vol = tick_vol.get(code).copied().unwrap_or(0);
                        if (sv.is_sealed_upper_limit() || sv.is_sealed_lower_limit())
                            && sv.effective_limit_seal_ratio() >= 0.15
                        {
                            sealed_ticks += 1;
                            sealed_volume += vol;
                        } else {
                            normal_ticks += 1;
                            normal_volume += vol;
                        }
                    }
                }
            }
            while session.civil_date() < next_trading {
                session.end_civil_day().unwrap();
            }
            completed_trading_days += 1;
        }

        let avg_sealed_vol = if sealed_ticks > 0 {
            sealed_volume as f64 / sealed_ticks as f64
        } else {
            0.0
        };
        let avg_normal_vol = if normal_ticks > 0 {
            normal_volume as f64 / normal_ticks as f64
        } else {
            0.0
        };

        let mut total_amp = 0.0_f64;
        let mut amp_days = 0_u64;
        let mut reversals = 0_u64;
        let mut max_up_streak = 0_u64;
        let mut max_down_streak = 0_u64;
        for (code, history) in session.state.candle_book.histories() {
            let skip = initial_candle_lens.get(code).copied().unwrap_or(0);
            let mut prev_sign = 0_i8;
            let mut up_streak = 0_u64;
            let mut down_streak = 0_u64;
            for bar in history.iter().skip(skip) {
                if bar.volume == 0 || bar.open.cents() <= 0 {
                    continue;
                }
                let amp = (bar.high.cents() - bar.low.cents()) as f64 / bar.open.cents() as f64;
                total_amp += amp;
                amp_days += 1;
                let sign = (bar.close.cents() - bar.open.cents()).signum() as i8;
                if sign != 0 {
                    if prev_sign != 0 && sign != prev_sign {
                        reversals += 1;
                    }
                    prev_sign = sign;
                }
                if sign > 0 {
                    up_streak += 1;
                    down_streak = 0;
                    max_up_streak = max_up_streak.max(up_streak);
                } else if sign < 0 {
                    down_streak += 1;
                    up_streak = 0;
                    max_down_streak = max_down_streak.max(down_streak);
                } else {
                    up_streak = 0;
                    down_streak = 0;
                }
            }
        }
        let avg_amp_pct = if amp_days > 0 {
            (total_amp / amp_days as f64) * 100.0
        } else {
            0.0
        };
        eprintln!(
            "[emergent-10d] sealed_ticks={sealed_ticks} avg_sealed_vol={avg_sealed_vol:.1} \
             sealed_by_kind={sealed_by_kind:?} \
             normal_ticks={normal_ticks} avg_normal_vol={avg_normal_vol:.1} \
             amp_days={amp_days} avg_amp={avg_amp_pct:.2}% reversals={reversals} \
             max_up_streak={max_up_streak} max_down_streak={max_down_streak}"
        );
        assert!(amp_days >= 8, "多日多股模拟应产生有效日 K 成交");
        assert!(
            reversals >= 1,
            "多日 K 线应自然涌现多空分歧与方向震荡，不应单边直线：reversals={reversals}"
        );
        if sealed_ticks >= 5 && avg_normal_vol > 0.0 {
            assert!(
                avg_sealed_vol <= avg_normal_vol,
                "涨跌停封板 tick 均量应缩量（不高于正常连续竞价）：sealed={avg_sealed_vol:.1}, normal={avg_normal_vol:.1}"
            );
        }
    }
}
