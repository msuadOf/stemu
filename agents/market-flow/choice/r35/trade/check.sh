# 提取实际报价闭包与兑现条件，分别验证原分价和比例开关，不编译整个引擎。
set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/trade-check-XXXXXX")
trap 'rm -rf -- "$d"' EXIT
src=packages/engine/src/runtime
mkdir -p "$d/$src/group"
cp "../../../../../$src/group.rs" "$d/$src/group.rs"
cp "../../../../../$src/group/rebound.rs" "$d/$src/group/rebound.rs"
(cd "$d" && git apply -) <trade.patch
f="$d/$src/group"
{
    printf 'mod r35_offset {\n'
    cat "$f/r35_offset.rs" tests.rs
    printf '}\nmod rebound {\n'
    sed "1s@//!@//@" "$f/rebound.rs"
    printf '}\n'
    sed '/在此嵌入实际闭包/,$d' quotes.rs
    sed -n '/let passive_ask = |offset| {/,/let sealed_up =/ { /let sealed_up =/!p; }' "$d/$src/group.rs"
    sed '1,/在此嵌入实际闭包/d' quotes.rs
} >"$d/test.rs"
rustc --edition=2021 -Ccodegen-units=8 --test "$d/test.rs" -o "$d/test"
R35_T=0 "$d/test" --test-threads=5 &
pid=$!
result=0
R35_T=1 "$d/test" --test-threads=5 || result=1
wait "$pid" || result=1
exit "$result"
