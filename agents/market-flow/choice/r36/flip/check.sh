# 外层统一以 9 秒进程树期限执行。使用实装补丁内的判断函数。
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d "${TMPDIR:?}/flip-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
src=packages/engine/src/runtime/group/retail_decision/r36_flip.rs
(cd "$tmp" && git apply --include="$src" -) <flip.patch
sed 's/pub(super) fn/pub fn/g' "$tmp/$src" >"$tmp/trial.rs"
cat tests.rs >> "$tmp/trial.rs"
rustc --edition=2021 -Ccodegen-units=4 --test "$tmp/trial.rs" -o "$tmp/check"
"$tmp/check" --test-threads=3
