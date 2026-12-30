# 单独编译研究夹具的金额换算模块，四个独立进程同时验证环境开关。
set -euo pipefail
: "${T:?需要临时目录}"
SOURCE=$PWD
mkdir "$T/units"
cd "$T/units"
git apply --include=packages/engine/src/strategy/fundamental/nominal.rs "$SOURCE/matched.patch"
cat > harness.rs <<'RUST'
#[path = "packages/engine/src/strategy/fundamental/nominal.rs"]
mod nominal;

#[test]
fn process_switch() {
    assert_eq!(
        nominal::active(),
        std::env::var("EXPECT_ACTIVE").expect("需传入预期值") == "yes"
    );
}
RUST
rustc --edition=2021 --test harness.rs -Ccodegen-units=8 -o check
pids=()
for a in 16 17 316 317;do
    expected=no
    if [[ $a == 31* ]];then expected=yes;fi
    R30_VALUE=matched R20="$a" EXPECT_ACTIVE="$expected" ./check --test-threads=7 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}";do wait "$p" || rc=1; done
exit "$rc"
