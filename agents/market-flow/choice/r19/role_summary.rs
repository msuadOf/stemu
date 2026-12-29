//! 只读双账户探针输出。以受理量分档，主动成交按引擎记录，不能从分档推断真实意图。
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bins_keep_gears_distinct() {
        let mut bins = Bins::default();
        bins.push("Inst", "Buy", 4900, 2400, 0, 2);
        bins.push("Inst", "Buy", 5000, 1900, 1000, 1);
        bins.push("Inst", "Buy", 10000, 0, 2400, 0);
        bins.push("Retail", "Sell", 500, 500, 0, 1);
        let pulse = &bins.0[&("Inst", "Buy", "5000-10000")];
        assert_eq!(pulse, [2, 15000, 1, 1900, 3400, 0, 0].as_slice());
        assert_eq!(
            &bins.0[&("Inst", "Buy", "other")],
            &[1, 4900, 1, 2400, 0, 1, 1]
        );
        assert_eq!(
            &bins.0[&("Retail", "Sell", "all")],
            &[1, 500, 1, 500, 0, 0, 0]
        );
    }
    #[test]
    #[should_panic]
    fn order_excess_is_not_reclassified() {
        Bins::default().push("Inst", "Buy", 1000, 900, 200, 1);
    }
}

use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::Path;

type Key = (&'static str, &'static str, &'static str);
#[derive(Default)]
struct Bins(BTreeMap<Key, [u64; 7]>);
impl Bins {
    fn push(&mut self, kind: &str, side: &str, qty: u64, active: u64, other: u64, levels: u64) {
        let side = match side {
            "Buy" => "Buy",
            "Sell" => "Sell",
            _ => panic!("未知方向"),
        };
        let (role, bin) = match kind {
            "Retail" => ("Retail", "all"),
            "Inst" => (
                "Inst",
                match qty {
                    300..=1000 => "300-1000",
                    5000..=10000 => "5000-10000",
                    _ => "other",
                },
            ),
            _ => panic!("未知角色"),
        };
        assert!(qty > 0 && active + other <= qty && (active == 0) == (levels == 0));
        self.add(
            (role, side, bin),
            [
                1,
                qty,
                u64::from(active > 0),
                active,
                other,
                u64::from(active >= 2000),
                u64::from(levels > 1),
            ],
        );
    }
    fn add(&mut self, key: Key, values: [u64; 7]) {
        let row = self.0.entry(key).or_default();
        for (x, y) in row.iter_mut().zip(values) {
            *x += y
        }
    }
    fn write(&self, out: &mut impl Write, seed: &str) {
        for ((kind, side, bin), [n, q, m, a, p, b, c]) in &self.0 {
            writeln!(
                out,
                "{seed},{kind},{side},{bin},{n},{q},{m},{a},{p},{b},{c}"
            )
            .unwrap();
        }
    }
}

fn run(dir: &Path, seed: u64) -> (Bins, Vec<String>) {
    let mut bins = Bins::default();
    let data = std::fs::read_to_string(dir.join(format!("{seed}.orders"))).unwrap();
    let mut orders = data.lines();
    assert_eq!(
        orders.next(),
        Some("day,date,code,tick,order,owner,kind,side,accepted,active,other,levels")
    );
    let mut totals = BTreeMap::<(u64, u64, String), [u64; 2]>::new();
    let number = |s: &str| s.parse::<u64>().unwrap();
    for line in orders {
        let x: Vec<_> = line.split(',').collect();
        assert_eq!(x.len(), 12);
        let qty = number(x[8]);
        let active = number(x[9]);
        let other = number(x[10]);
        let levels = number(x[11]);
        let tick = number(x[3]);
        if (16..=252).contains(&tick) {
            bins.push(x[6], x[7], qty, active, other, levels);
        } else {
            assert_eq!(active, 0);
            assert!(other <= qty);
        }
        let key = (number(x[0]), number(x[5]), x[2].to_string());
        totals.entry(key).or_default()[usize::from(x[7] == "Sell")] += active + other;
    }
    let data = std::fs::read_to_string(dir.join(format!("{seed}.accounts"))).unwrap();
    let mut accounts = data.lines();
    assert_eq!(
        accounts.next(),
        Some("day,date,code,owner,kind,cash0,cash1,qty0,qty1,buy,sell,fees")
    );
    let mut last = BTreeMap::new();
    let mut daily = vec![];
    for line in accounts {
        let x: Vec<_> = line.split(',').collect();
        assert_eq!(x.len(), 12);
        let day = number(x[0]);
        let id = number(x[3]);
        let key = (day, id, x[2].to_string());
        let legs = [number(x[9]), number(x[10])];
        assert_eq!(totals.remove(&key).unwrap_or_default(), legs);
        let before = (number(x[5]), number(x[7]));
        let after = (number(x[6]), number(x[8]));
        let start = match last.get(&id) {
            Some(&(d, code, kind, prev, opening)) => {
                assert_eq!((day, x[2], x[4], before), (d + 1, code, kind, prev));
                opening
            }
            None => {
                assert_eq!(day, 1);
                before
            }
        };
        assert!(legs[1] <= before.1 && after.1 == before.1 - legs[1] + legs[0]);
        last.insert(id, (day, x[2], x[4], after, start));
        let drift = |n: u64, base: u64| 100.0 * (n as f64 / base as f64 - 1.0);
        assert!(start.0 > 0 && start.1 > 0);
        daily.push(format!(
            "{seed},{line},{:.6},{:.6}",
            drift(after.0, start.0),
            drift(after.1, start.1)
        ));
    }
    assert_eq!(last.len(), 10);
    assert!(last.values().all(|v| v.0 == 5) && totals.is_empty());
    (bins, daily)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let inp = args.next().expect("缺少双账户输入目录");
    let out = args.next().expect("缺少空输出目录");
    assert!(args.next().is_none());
    let seeds = [7, 13, 42, 89, 503, 607, 709, 2001, 2002, 2003, 2004, 2005];
    println!("逐户交割与受理分档并发 12 路");
    let handles = seeds.map(|seed| {
        let dir = inp.clone();
        std::thread::spawn(move || run(Path::new(&dir), seed))
    });
    let mut total = Bins::default();
    let open =
        |name: &str| BufWriter::new(std::fs::File::create_new(Path::new(&out).join(name)).unwrap());
    let mut roles = open("roles.csv");
    let mut inventory = open("inventory.csv");
    writeln!(roles,"seed,kind,side,accepted_range,orders,accepted,active_orders,active,other,active_ge2000,multi_level").unwrap();
    writeln!(inventory,"seed,day,date,code,owner,kind,cash0,cash1,qty0,qty1,buy,sell,fees,cash_drift_pct,qty_drift_pct").unwrap();
    for (seed, handle) in seeds.into_iter().zip(handles) {
        let (bins, daily) = handle.join().expect("逐户交割复核异常");
        bins.write(&mut roles, &seed.to_string());
        for (k, v) in bins.0 {
            total.add(k, v)
        }
        for line in daily {
            writeln!(inventory, "{line}").unwrap();
        }
    }
    total.write(&mut roles, "all");
    roles.flush().unwrap();
    inventory.flush().unwrap();
}
