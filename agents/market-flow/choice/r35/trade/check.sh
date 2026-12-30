# 只提取研究补丁内实际使用的换算函数。
set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/trade-check-XXXXXX")
trap 'rm -rf -- "$d"' EXIT
file=packages/engine/src/runtime/group/r35_offset.rs
(cd "$d" && git apply --include="$file" -) <trade.patch
cat "$d/$file" tests.rs > "$d/test.rs"
rustc --edition=2021 -Ccodegen-units=8 --test "$d/test.rs" -o "$d/test"
"$d/test" --test-threads=5
