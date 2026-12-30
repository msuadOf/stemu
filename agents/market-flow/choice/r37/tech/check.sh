# 用实际探针对应的技术分实现和类型，外层以 9 秒进程树期限执行。
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d "${TMPDIR:?}/tech-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
p=packages/engine/src
lib=$R/target/smoke
cp tests.rs "$tmp/"
cp "$R/probe/$p/plans/candidates/"{signals,types}.rs "$tmp/"
cp "$R/probe/$p/session/decision_chain/retail_analysis/personal.rs" "$tmp/"
err=("$lib"/deps/libthiserror-*.rlib)
test "${#err[@]}" -eq 1
rustc -Adead_code --edition=2021 --test -Ccodegen-units=4 -Ldependency="$lib/deps" \
    --extern engine="$lib/libengine.rlib" --extern thiserror="${err[0]}" "$tmp/tests.rs" -o "$tmp/check"
"$tmp/check" --test-threads=6
