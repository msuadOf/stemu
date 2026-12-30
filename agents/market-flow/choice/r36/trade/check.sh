# 调用方提供 9 秒进程树期限。
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d "${TMPDIR:?}/queue-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
src=packages/engine/src/runtime/group/r36_wait.rs
(cd "$tmp"; git apply --include="$src" -) < trade.patch
cat "$tmp/$src" tests.rs > "$tmp/check.rs"
rustc --edition=2021 --test -Ccodegen-units=4 "$tmp/check.rs" -o "$tmp/run"
"$tmp/run" --test-threads=4
