# 在缓存中提取研究补丁同一份函数进行短测。
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d "$TMPDIR/test-XXXXXXXX")
if [[ ${1:?需要 base 或 ext_book} == base ]]; then
    echo 'fn outside(_: &[(i64,u64)], _: &[(i64,u64)], _: impl IntoIterator<Item=(i64,u64)>) -> Option<(Option<i64>,f64)> { None }' > "$tmp/run.rs"
elif [[ $1 == ext_book ]]; then
    (cd "$tmp" && git apply --include=packages/engine/src/strategy/hot/external.rs -) <hot.patch
    cp "$tmp/packages/engine/src/strategy/hot/external.rs" "$tmp/run.rs"
else
    exit 1
fi
cat tests.rs >>"$tmp/run.rs"
rustc --edition=2021 -Ccodegen-units=8 --test "$tmp/run.rs" -o "$tmp/tests"
"$tmp/tests" --test-threads 4
