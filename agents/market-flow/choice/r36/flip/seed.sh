# 只创建同一夹具的开局，从公开的初始历史中提取技术窗口。复用本轮已编译的库。
set -euo pipefail
tmp=$(mktemp -d "${TMPDIR:?}/seed-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
src=$R/probe/agents/market-flow/choice/r20/probe
lib=$R/target/smoke
{
    printf '#[path = "%s/setup.rs"]\nmod testbed;\nuse engine::SessionSetup;\n' "$src"
    sed -n '/^fn setup(arm:/,/^}$/p' "$src/probe.rs"
    cat <<'RS'
fn main() {
    let session = engine::GameSession::new(setup(316), 2004).expect("固定开局失败");
    let map = session.runtime_daily_histories();
    let id = session.stock_id("600101").expect("样本股缺失");
    let (history, n) = &map[&id];
    assert_eq!(*n as usize,history.iter().filter(|b| b.4>0).count());
    assert!(*n>=60);
    println!("close,qty");
    for (_,_,_,close,qty) in history { println!("{close},{qty}"); }
}
RS
} > "$tmp/seed.rs"
RUSTC_BOOTSTRAP=1 rustc -Adead_code -Zthreads=8 --edition=2021 -Ccodegen-units=16 -Ldependency="$lib/deps" --extern engine="$lib/libengine.rlib" "$tmp/seed.rs" -o "$tmp/seed"
R20=316 R35_CAGE=0 R35_UNIT=10 R35_DENSITY=1 R36_SCORE=1 R36_FLIP=0 "$tmp/seed"
