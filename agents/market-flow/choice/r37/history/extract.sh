# 取本轮五股夹具的开局收盘，另独立扩样。只读取引擎，不推进交易。
set -euo pipefail
tmp=$(mktemp -d "${TMPDIR:?}/history-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
src=$R/probe/agents/market-flow/choice/r20/probe
lib=$R/target/smoke
candles=$R/probe/packages/engine/src/session/candles.rs
{
    printf '#[path = "%s/setup.rs"]\nmod testbed;\nuse engine::{DailyCandle, Money, SessionSetup, SplitMix64, StockCode, StockSpec};\n' "$src"
    sed -n '/^fn setup(arm:/,/^}$/p' "$src/probe.rs"
    sed -n '/^fn random_signed(/,/^}$/p; /^fn quantize_cents(/,/^}$/p; /^pub(super) fn stock_code_hash(/,/^}$/p' "$candles" | sed 's/^pub(super) //'
    # 引擎从近到远生成，扩样只取最近 60 根。时间戳不参与价格计算。
    echo 'fn recent(stock: &StockSpec, seed: u64) -> Vec<i64> {
        const PRESET_HISTORY_DAYS: usize = 60;'
    sed -n '/^            let mut rng =$/,/^            newest_first.reverse();$/p' "$candles" | sed 's/time: candle_date_time(.*),/time: 0,/;s/for recency in/for _ in/'
    cat <<'RS'
    newest_first.iter().map(|b| b.close.cents()).collect()
}

fn main() {
    let arm: u32 = std::env::var("R20").unwrap().parse().unwrap();
    let setup = setup(arm);
    let mut args = std::env::args().skip(1);
    let first: u64 = args.next().unwrap().parse().unwrap();
    let count: u64 = args.next().unwrap().parse().unwrap();
    for seed in first..first + count {
        // 主样本和每 512 个扩样中的首个种子，均逐分核对完整 GameSession。
        let full = (seed == first).then(|| engine::GameSession::new(setup.clone(), seed).expect("开局失败"));
        for stock in &setup.stocks {
            let code = &stock.code.0;
            let prices = recent(stock, seed);
            assert_eq!(prices.len(), 60);
            assert_eq!(prices[59], stock.initial_price.cents());
            if let Some(session) = &full {
                let id = session.stock_id(code).expect("样本股缺失");
                let map = session.runtime_daily_histories();
                let (history, n) = &map[&id];
                assert_eq!(*n, 360);
                assert_eq!(history.len(), 360);
                assert!(history.iter().all(|bar| bar.4 > 0 && bar.3 > 0));
                assert_eq!(prices, history.iter().skip(300).map(|bar| bar.3).collect::<Vec<_>>());
            }
            println!("{arm},{seed},{code},{}", prices.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
        }
    }
}
RS
} > "$tmp/seed.rs"
RUSTC_BOOTSTRAP=1 rustc -Adead_code -Zthreads=8 --edition=2021 -Ccodegen-units=16 -Ldependency="$lib/deps" --extern engine="$lib/libengine.rlib" "$tmp/seed.rs" -o "$tmp/seed"
export tmp R35_CAGE=0 R35_UNIT=10 R35_DENSITY=1 R36_SCORE=1 R36_FLIP=0
for arm in 16 316; do
    for seed in $(cat "$R/log/seeds"); do echo "$arm $seed 1"; done
    for seed in $(seq 1000000 512 1008191); do echo "$arm $seed 512"; done
done | xargs -P 12 -n 3 bash -c 'R20="$1" "$tmp/seed" "$2" "$3" > "$tmp/$1-$2.csv"' _
cat "$tmp"/*.csv | LC_ALL=C sort -t, -k1,1n -k2,2n -k3,3
