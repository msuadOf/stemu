//! Noise 散户对下一分钟收盘价相对最近完整分钟收盘价的主观分布。
//! 个人每次看到行情时从公开窗口重算，不因同一分钟内反复观察而重复累积证据。

use crate::Money;

#[derive(Debug, PartialEq)]
pub(super) struct PriceBelief {
    up: f64,
    flat: f64,
    down: f64,
}

impl PriceBelief {
    /// 三种结果各有一份先验。Noise 有均值回归倾向，近期偏离相对于
    /// 本人 dip_threshold 越大，越偏信反转。已有的阈值校验由调用方完成。
    /// 同一窗口的分钟方向频率再提供至多一份证据，避免把 30 个相邻
    /// 价格变动当成 30 次独立预测。权重属于游戏假设，未做外部校准。
    pub(super) fn observe(deviation: f64, dip_threshold: f64, closes: &[Money]) -> Self {
        const WINDOW: usize = 30;
        let reversion = deviation / (dip_threshold + deviation.abs());
        let mut up = 0;
        let mut flat = 0;
        let mut down = 0;
        for pair in closes.windows(2).rev().take(WINDOW) {
            match pair[1].cmp(&pair[0]) {
                std::cmp::Ordering::Greater => up += 1,
                std::cmp::Ordering::Equal => flat += 1,
                std::cmp::Ordering::Less => down += 1,
            }
        }
        let weight = 1.0 / WINDOW as f64;
        let total = 3.0 + f64::from(up + flat + down) * weight;
        Self {
            up: (1.0 - reversion + f64::from(up) * weight) / total,
            flat: (1.0 + f64::from(flat) * weight) / total,
            down: (1.0 + reversion + f64::from(down) * weight) / total,
        }
    }

    /// 基础交易需求已经到达。无方向时仍按 Noise 的等概率偏好分配两侧。
    pub(super) fn buy_probability(&self) -> f64 {
        self.up + self.flat * 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prior_uses_personal_dip_threshold_and_has_no_forced_direction() {
        let flat = PriceBelief::observe(0.0, 0.02, &[]);
        assert_eq!(flat.buy_probability(), 0.5);
        let sensitive = PriceBelief::observe(0.02, 0.015, &[]);
        let patient = PriceBelief::observe(0.02, 0.08, &[]);
        assert!(sensitive.buy_probability() < patient.buy_probability());
        assert!(patient.buy_probability() < 0.5);
        assert!(PriceBelief::observe(-0.02, 0.015, &[]).buy_probability() > 0.5);
    }

    #[test]
    fn posterior_is_bounded_normalized_and_only_uses_last_thirty_moves() {
        // 第一笔 1 分到 1000 分的跳升已经移出窗口。
        let mut closes = vec![Money::from_cents(1)];
        closes.extend([Money::from_cents(1000); 31]);
        let belief = PriceBelief::observe(0.0, 0.02, &closes);
        assert_eq!(belief, PriceBelief::observe(0.0, 0.02, &closes[1..]));
        assert_eq!(belief.flat, 0.5);
        assert_eq!(belief.buy_probability(), 0.5);
        for change in [-0.8, -0.02, 0.0, 0.1, 1.5] {
            let p = PriceBelief::observe(change, 0.015, &closes);
            assert!((p.up + p.down + p.flat - 1.0).abs() < 1e-12);
            assert!([p.up, p.down, p.flat].iter().all(|&v| v > 0.0 && v < 1.0));
        }
    }
}
