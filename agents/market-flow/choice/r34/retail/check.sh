# 只提取已装配的两个纯判断并行复核，不依赖整个引擎。
set -euo pipefail
cd "$(dirname "$0")"
temp=$(mktemp -d "${TMPDIR:?}/tests-XXXXXXXX")
trap 'rm -rf -- "$temp"' EXIT
src=packages/engine/src/runtime/group/r34_retail.rs
(cd "$temp" && git apply --include="$src" -) <retail.patch
cat "$temp/$src" tests.rs >"$temp/tests.rs"
/usr/bin/python3 -B -m unittest &
pid=$!
rustc --edition=2021 --test -Ccodegen-units=4 "$temp/tests.rs" -o "$temp/check"
"$temp/check" --test-threads=4
wait "$pid"
