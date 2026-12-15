//! 散户开盘集合竞价的个人估价。只读已完成日 K，不观察未公开的委托。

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
        let &(open, _, _, close, _) = recent.clone().next()?;
        let (sum, count) = recent.fold((0.0, 0), |(sum, count), &(_, high, low, close, _)| {
            (sum + (high - low) as f64 / close as f64, count + 1)
        });
        // 用相对振幅描述分歧，避免把除权前的绝对价格带回当日。
        let half_range = sum / (2.0 * f64::from(count));
        let body = (close - open) as f64 / open as f64;
        let outlook = match style {
            RetailStyle::Momentum => body,
            RetailStyle::Panic => body.min(0.0),
            RetailStyle::DipBuyer => -body.abs(),
            RetailStyle::LongTerm | RetailStyle::Dormant | RetailStyle::Noise => 0.0,
        };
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

    pub(crate) fn quote(
        self,
        stock: &StockView,
        direction: i64,
        patient: bool,
        chase: f64,
    ) -> Money {
        let last = stock.last_price;
        let offset = last
            .apply_rate(self.revision)
            .expect("历史相对涨幅折算为分");
        let concession = if patient {
            0
        } else {
            last.apply_rate(self.half_range * chase)
                .expect("竞价让价折算为分")
                .cents()
                .max(1)
        };
        Money::from_cents(
            last.cents()
                .saturating_add(offset.cents())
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
            recent_prices: vec![],
            recent_market_minute_prices: vec![],
            relative_volume: 0.0,
            order_book_imbalance: 0.0,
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
}
