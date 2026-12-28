//! 散户开盘及首笔成交前的个人估价。只读已完成日 K 与当时公开盘口。

use super::{Money, RetailStyle, Rng, StockView};
use crate::plans::CandidateAssessment;

#[derive(Clone, Copy)]
pub(crate) struct OpeningEstimate {
    revision: f64,
    half_range: f64,
}

impl OpeningEstimate {
    pub(crate) fn observe(
        bars: &[(i64, i64, i64, i64, u64)],
        style: RetailStyle,
        assessment: Option<&CandidateAssessment>,
        rng: &mut dyn Rng,
    ) -> Option<Self> {
        let recent = bars.iter().rev().filter(|bar| bar.4 > 0).take(5);
        let mut recent_iter = recent.clone();
        let &(open, _, low, close, _) = recent_iter.next()?;
        let prev_close = recent_iter.next().map(|bar| bar.3);
        let (sum, count) = recent.fold((0.0, 0), |(sum, count), &(_, high, low, close, _)| {
            (sum + (high - low) as f64 / close as f64, count + 1)
        });
        // 用相对振幅描述分歧，避免把除权前的绝对价格带回当日。
        let mut half_range = sum / (2.0 * f64::from(count));
        let body = (close - open) as f64 / open as f64;
        // 昨日涨跌停收盘（含一字板零振幅）：套牢盘恐慌或连板溢价会自然带入次日集合竞价。
        let prev_day_return = prev_close
            .filter(|&prev| prev > 0)
            .map(|prev| (close - prev) as f64 / prev as f64);
        let limit_down_close = prev_day_return
            .is_some_and(|ret| ret <= -0.095 || (close == low && ret <= -0.07));
        let limit_up_close = prev_day_return.is_some_and(|ret| ret >= 0.095);
        let mut outlook = match style {
            RetailStyle::Momentum => body,
            RetailStyle::Panic => body.min(0.0),
            RetailStyle::DipBuyer => -body.abs(),
            RetailStyle::LongTerm | RetailStyle::Dormant | RetailStyle::Noise => 0.0,
        };
        if limit_down_close {
            outlook += match style {
                RetailStyle::Panic => -0.10,
                RetailStyle::Momentum => -0.07,
                RetailStyle::Noise => -0.05,
                RetailStyle::DipBuyer => -0.025,
                RetailStyle::LongTerm | RetailStyle::Dormant => -0.015,
            };
            half_range = half_range.max(0.03);
        } else if limit_up_close {
            outlook += match style {
                RetailStyle::Momentum => 0.05,
                RetailStyle::Noise => 0.025,
                RetailStyle::Panic => 0.01,
                RetailStyle::DipBuyer | RetailStyle::LongTerm | RetailStyle::Dormant => 0.0,
            };
            half_range = half_range.max(0.025);
        }
        let judgment = match assessment {
            Some(CandidateAssessment::Scored { score, .. }) => f64::from(score.value()) / 10_000.0,
            _ => 0.0,
        };
        // 两次独立采样之差使多数预期靠近中心，少数人偏离较远。
        let disagreement = rng.next_f64() - rng.next_f64();
        Some(Self {
            revision: outlook * 0.5 + half_range * (judgment + disagreement),
            half_range,
        })
    }

    /// 将相对判断落在当日观察价上。个人参考价本身不受买卖方向的申报边界截断。
    pub(crate) fn reference(self, last: Money) -> Money {
        let offset = last
            .apply_rate(self.revision)
            .expect("历史相对涨幅折算为分");
        Money::from_cents(last.cents().saturating_add(offset.cents()))
    }

    /// 首笔前，只有双边报价一致偏离本人估价时，才向盘口中间价修订判断。
    pub(crate) fn before_trade(
        self,
        last: Money,
        bid: Option<i64>,
        ask: Option<i64>,
        chase: f64,
    ) -> Money {
        let prior = self.reference(last);
        let (Some(bid), Some(ask)) = (bid, ask) else {
            return prior;
        };
        if bid <= 0 || bid >= ask || (bid..=ask).contains(&prior.cents()) {
            return prior;
        }
        // 以本人估价用的日内振幅衡量不确定性，以价差衡量盘口噪声。
        // 两边报价离得越远，越不依赖中间价。一次修订最多采信一个历史振幅。
        let range = last.cents() as f64 * (2.0 * self.half_range);
        let spread = (ask - bid) as f64;
        let trust = chase * range.powi(2) / (range.powi(2) + spread.powi(2));
        let delta =
            (i128::from(bid) + i128::from(ask) - 2 * i128::from(prior.cents())) as f64 / 2.0;
        let shift = (delta.clamp(-range, range) * trust).round_ties_even() as i64;
        Money::from_cents(prior.cents().saturating_add(shift))
    }

    pub(crate) fn quote(
        self,
        stock: &StockView,
        direction: i64,
        patient: bool,
        chase: f64,
    ) -> Money {
        let last = stock.last_price;
        let concession = if patient {
            0
        } else {
            last.apply_rate(self.half_range * chase)
                .expect("竞价让价折算为分")
                .cents()
                .max(1)
        };
        Money::from_cents(
            self.reference(last)
                .cents()
                .saturating_add(direction * concession),
        )
        .clamp(stock.min_sell_price, stock.max_buy_price)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SplitMix64;

    #[test]
    fn pre_trade_belief_updates_only_from_credible_two_sided_quotes() {
        // 个人估价 1,000 分，历史平均日内振幅 20 分。盘口更紧时，中间价更可信。
        let view = OpeningEstimate {
            revision: 0.0,
            half_range: 0.01,
        };
        let price = |bid, ask, chase| {
            view.before_trade(Money::from_cents(1_000), bid, ask, chase)
                .cents()
        };
        let tight = price(Some(1_007), Some(1_009), 1.0);
        assert_eq!(tight, 1_008);
        assert_eq!(price(Some(991), Some(993), 1.0), 992);
        assert_eq!(price(Some(1_007), Some(1_009), 0.5), 1_004);
        assert_eq!(price(Some(1_007), Some(1_009), 0.0), 1_000);
        assert_eq!(price(Some(1_007), None, 1.0), 1_000);
        assert_eq!(price(None, Some(993), 1.0), 1_000);
        assert_eq!(price(Some(1_009), Some(1_007), 1.0), 1_000);
        assert_eq!(price(Some(1_009), Some(1_009), 1.0), 1_000);
        assert_eq!(price(Some(999), Some(1_009), 1.0), 1_000);
        assert_eq!(price(Some(1_001), Some(1_100), 1.0), 1_001);
        assert!(price(Some(1_095), Some(1_097), 1.0) <= 1_020);
        // 振幅为零时，没有正的历史振幅可以支持修订。
        let flat = OpeningEstimate {
            revision: 0.0,
            half_range: 0.0,
        };
        assert_eq!(
            flat.before_trade(Money::from_cents(1_000), Some(1_007), Some(1_009), 1.0)
                .cents(),
            1_000
        );
    }

    #[test]
    fn opening_views_differ_by_style_and_ignore_inactive_days() {
        let estimate = |bars: &[_], style| {
            OpeningEstimate::observe(bars, style, None, &mut SplitMix64::new(7))
        };
        let rally = (1000, 1080, 990, 1060, 500);
        let inactive = (800, 800, 800, 800, 0);
        assert!(estimate(&[inactive], RetailStyle::Noise).is_none());
        let view = |style| estimate(&[rally, inactive], style).unwrap().revision;
        assert!(view(RetailStyle::Momentum) > view(RetailStyle::Noise));
        assert!(view(RetailStyle::DipBuyer) < view(RetailStyle::Noise));
        assert_eq!(view(RetailStyle::Panic), view(RetailStyle::Noise));
        assert_eq!(
            view(RetailStyle::Momentum),
            estimate(&[rally], RetailStyle::Momentum).unwrap().revision
        );
        let fall = [(1060, 1080, 990, 1000, 500)];
        assert!(
            estimate(&fall, RetailStyle::Panic).unwrap().revision
                < estimate(&fall, RetailStyle::Noise).unwrap().revision
        );
    }

    #[test]
    fn opening_quotes_use_today_reference_urgency_and_daily_bounds() {
        let stock = StockView {
            last_price: Money::from_cents(500),
            best_bid: None,
            best_ask: None,
            min_sell_price: Money::from_cents(450),
            max_buy_price: Money::from_cents(550),
            daily_upper_limit: Money::from_cents(550),
            daily_lower_limit: crate::Money::ZERO,
            recent_prices: vec![],
            recent_market_minute_prices: vec![],
            relative_volume: 0.0,
            order_book_imbalance: 0.0,
            limit_seal_ratio: 0.0,
        };
        let estimate = OpeningEstimate::observe(
            &[(1000, 1000, 1000, 1000, 100)],
            RetailStyle::Momentum,
            None,
            &mut SplitMix64::new(7),
        )
        .unwrap();
        assert_eq!(estimate.quote(&stock, 1, true, 0.5), stock.last_price);
        let active = OpeningEstimate {
            revision: 0.0,
            half_range: 0.04,
        };
        assert!(active.quote(&stock, -1, false, 0.5) < active.quote(&stock, -1, true, 0.5));
        assert!(active.quote(&stock, 1, false, 0.5) > active.quote(&stock, 1, true, 0.5));
        for (side, bound) in [(1, stock.max_buy_price), (-1, stock.min_sell_price)] {
            let extreme = OpeningEstimate {
                revision: side as f64 * 0.2,
                ..active
            };
            assert_eq!(extreme.quote(&stock, side, true, 0.5), bound);
        }
    }

    #[test]
    fn limit_down_close_induces_overnight_gap_down_quote_even_on_zero_amplitude_bar() {
        // 昨日一字跌停（open==high==low==close=900，前日收盘 1000），盘中振幅为 0 但套牢盘恐慌。
        let bars = [
            (1000, 1020, 990, 1000, 500),
            (900, 900, 900, 900, 100),
        ];
        let mut panic_sum = 0.0;
        let mut noise_sum = 0.0;
        for seed in 1..=50 {
            panic_sum += OpeningEstimate::observe(
                &bars,
                RetailStyle::Panic,
                None,
                &mut SplitMix64::new(seed),
            )
            .unwrap()
            .revision;
            noise_sum += OpeningEstimate::observe(
                &bars,
                RetailStyle::Noise,
                None,
                &mut SplitMix64::new(seed),
            )
            .unwrap()
            .revision;
        }
        assert!(
            panic_sum / 50.0 <= -0.04,
            "一字跌停次日集合竞价恐慌盘应有明显低开预期：avg={}",
            panic_sum / 50.0
        );
        assert!(
            noise_sum / 50.0 <= -0.02,
            "一字跌停次日普通持仓者也应带有负向低开偏置：avg={}",
            noise_sum / 50.0
        );
    }
}
