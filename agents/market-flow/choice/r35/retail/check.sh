# 取实际补丁中的距离、卖价和等待判断，与主线原有的等待单测一起复核。
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d "${TMPDIR:?}/distance-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
path=packages/engine/src/strategy/zi_noise
mkdir -p "$tmp/$path"
cp "../../../../../$path/wait_cost.rs" "$tmp/$path/"
(cd "$tmp"; git apply --include="$path/*" -) <retail.patch
cp "$tmp/$path/wait_cost.rs" "$tmp/"
echo 'mod wait_cost;' >"$tmp/tests.rs"
cat "$tmp/$path/r35.rs" tests.rs >>"$tmp/tests.rs"
/usr/bin/python3 -B -m unittest test_compare_retail &
pid=$!
rustc --test --edition 2021 -Ccodegen-units=4 "$tmp/tests.rs" -o "$tmp/run"
R35_RETAIL=1 "$tmp/run" --test-threads=6
wait "$pid"
