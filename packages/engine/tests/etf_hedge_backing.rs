//! ETF 成份股对冲“有依据”属性测试：做市商零自有库存，成份股买单只能由 ETF 盘口真实溢价买单驱动。
//!
//! 不引入新依赖：固定种子的 xorshift 伪随机枚举 20000 组输入，失败时输出完整输入便于复现。

use engine::etf::{
    backed_whole_baskets, compute_pcf_arbitrage_intents, ConstituentPcfSnap, EtfConstituentWeight,
    EtfMarketConfig, HedgeIntent,
};
use engine::{Money, Side, StockCode};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn cfg() -> EtfMarketConfig {
    EtfMarketConfig {
        etf_code: StockCode("510300".into()),
        constituents: vec![
            EtfConstituentWeight {
                code: StockCode("600101".into()),
                weight_bp: 5000,
            },
            EtfConstituentWeight {
                code: StockCode("002156".into()),
                weight_bp: 5000,
            },
        ],
        hedging_enabled: true,
    }
}

fn buys(v: &[HedgeIntent]) -> Vec<(String, u64, i64)> {
    v.iter()
        .filter(|h| h.side == Side::Buy)
        .map(|h| (h.code.0.clone(), h.qty, h.price.cents()))
        .collect()
}

#[test]
fn constituent_buys_are_always_backed_by_whole_baskets_of_etf_bid_depth() {
    let cfg = cfg();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for case in 0..20_000u32 {
        let lot = 100u64;
        let basket = (1 + rng.below(20)) * 100_000;
        let pcf = [(1 + rng.below(10)) * 50_000, (1 + rng.below(10)) * 50_000];
        let iopv = 100 + rng.below(5_000) as i64;
        // 买一价在 IOPV 上下 ±15% 内波动，覆盖折价/平价/溢价
        let bid_c = (iopv * (85 + rng.below(31) as i64)) / 100;
        let ask_c = bid_c + 1 + rng.below(3) as i64;
        let depth = rng.below(60) * basket / 3;
        let cash = Money::from_cents(rng.below(1_000_000_000_000) as i64);
        let blocked0 = rng.below(4) == 0; // 25% 概率首只成份股涨停封死
        let comps: Vec<ConstituentPcfSnap> = (0..2)
            .map(|i| {
                let px = 500 + rng.below(5_000) as i64;
                let upper = px * 110 / 100;
                let is_blocked = i == 0 && blocked0;
                ConstituentPcfSnap {
                    code: StockCode(if i == 0 { "600101" } else { "002156" }.into()),
                    shares_per_basket: pcf[i],
                    last_price: Money::from_cents(if is_blocked { upper } else { px }),
                    best_bid: Some(Money::from_cents(if is_blocked { upper } else { px })),
                    best_ask: if is_blocked {
                        None
                    } else {
                        Some(Money::from_cents(px + 1))
                    },
                    lower_limit: Money::from_cents(px * 90 / 100),
                    upper_limit: Money::from_cents(upper),
                    held_shares: rng.below(3) * pcf[i],
                    sellable_shares: rng.below(3) * pcf[i],
                }
            })
            .collect();
        let cage = rng.below(2) == 1;
        let run = || {
            compute_pcf_arbitrage_intents(
                &cfg,
                Money::from_cents(iopv),
                Some(Money::from_cents(bid_c)),
                Some(Money::from_cents(ask_c)),
                depth,
                cash,
                basket,
                &comps,
                lot,
                cage,
            )
        };
        let a = run();
        let ctx = format!(
            "case={case} basket={basket} pcf={pcf:?} iopv={iopv} bid={bid_c} ask={ask_c} depth={depth} cash={cash:?} blocked0={blocked0}"
        );
        let buys_a = buys(&a);
        // 1. 没有溢价买单（买一价 ≤ IOPV）或深度凑不满一整篮 → 一笔买单都没有
        let backed = backed_whole_baskets(depth, basket, 50);
        if bid_c <= iopv || backed == 0 {
            assert!(buys_a.is_empty(), "无依据却下了买单 {buys_a:?} {ctx}");
        }
        // 2. 每只成份股买入量 ≤ 依据整篮数 × 每篮股数，且为手数整数倍
        for (code, qty, _) in &buys_a {
            let per = if code == "600101" { pcf[0] } else { pcf[1] };
            assert!(
                *qty <= backed * per,
                "{code} 买入 {qty} 超过依据 {backed} 篮 × {per} {ctx}"
            );
            assert_eq!(qty % lot, 0, "{code} 买入量 {qty} 非手数整数倍 {ctx}");
        }
        // 3. 涨停封死的成份股不得挂买单
        if blocked0 {
            assert!(
                buys_a.iter().all(|(c, _, _)| c != "600101"),
                "封死股被挂买单 {ctx}"
            );
        }
        // 4. 开启价格笼子时，每笔成份股买卖对冲价均不得越出大 A ±2% / ±0.10 元笼子边界
        if cage {
            for h in &a {
                let comp = comps.iter().find(|c| c.code == h.code).unwrap();
                let low = comp.lower_limit.cents().max(1);
                let high = comp.upper_limit.cents().max(low);
                match h.side {
                    Side::Buy => {
                        let ref_px = comp
                            .best_ask
                            .filter(|p| p.cents() > 0)
                            .or_else(|| comp.best_bid.filter(|p| p.cents() > 0))
                            .map(|p| p.cents())
                            .unwrap_or(comp.last_price.cents().max(1));
                        let ceil = ((i128::from(ref_px) * 102) / 100)
                            .max(i128::from(ref_px) + 10)
                            .clamp(i128::from(low), i128::from(high))
                            as i64;
                        assert!(
                            h.price.cents() <= ceil,
                            "开启笼子时买单价 {} 超出上沿 {} {ctx}",
                            h.price.cents(),
                            ceil
                        );
                    }
                    Side::Sell => {
                        let ref_px = comp
                            .best_bid
                            .filter(|p| p.cents() > 0)
                            .or_else(|| comp.best_ask.filter(|p| p.cents() > 0))
                            .map(|p| p.cents())
                            .unwrap_or(comp.last_price.cents().max(1));
                        let floor = ((i128::from(ref_px) * 98 + 99) / 100)
                            .min((i128::from(ref_px) - 10).max(1))
                            .clamp(i128::from(low), i128::from(high))
                            as i64;
                        assert!(
                            h.price.cents() >= floor,
                            "开启笼子时卖单价 {} 低于下沿 {} {ctx}",
                            h.price.cents(),
                            floor
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn backed_whole_baskets_matches_floor_division_with_cap() {
    let mut rng = Rng(42);
    for _ in 0..50_000 {
        let depth = rng.next() >> rng.below(40);
        let basket = rng.below(2_000_000);
        let cap = rng.below(200);
        let n = backed_whole_baskets(depth, basket, cap);
        if basket == 0 {
            assert_eq!(n, 0);
        } else {
            assert_eq!(n, (depth / basket).min(cap));
            assert!(u128::from(n) * u128::from(basket) <= u128::from(depth));
        }
    }
}
