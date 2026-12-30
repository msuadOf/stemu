# 仅在新目录编译耐心委托的让价函数，原版从报价代码核实三处都用一分。
set -euo pipefail
: "${R:?请设定 R31 根目录}"
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d "$R/tmp/retail-tests-XXXXXXXX")
export TMPDIR="$work"
cd "$work"
src=packages/engine/src/strategy
mkdir -p "$src/zi_noise"
cp "$here/../../../../../$src/zi_noise.rs" "$src/"
case $1 in
  main)
    [[ $(grep -Ec 'reference(\(\))?\.saturating_(add|sub)\(1\)' "$src/zi_noise.rs") == 3 ]]
    echo 'fn allowance(_: i64, _: f64, _: bool) -> i64 { 1 }' > guard.rs;;
  guard)
    git apply --include="$src/*" "$here/retail.patch"
    sed "s/pub(super) fn/fn/g" "$src/zi_noise/guard.rs" > guard.rs;;
  *) exit 1;;
esac
cat "$here/check.rs" >> guard.rs
rustc --edition=2021 -Ccodegen-units=8 --test guard.rs -o check
./check --test-threads 8
