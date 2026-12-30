# 只读取补丁内的实际逻辑，不构建 engine。
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d "${TMPDIR:?}/short-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
src=packages/engine/src/runtime/group/r34_sale.rs
(cd "$tmp"; git apply --include="$src" -) < inst.patch
cat "$tmp/$src" tests.rs > "$tmp/test.rs"
/usr/bin/python3 -B -m unittest test_review &
py=$!
rustc --edition=2021 -Ccodegen-units=4 --test "$tmp/test.rs" -o "$tmp/test"
"$tmp/test" --test-threads=3
wait "$py"
