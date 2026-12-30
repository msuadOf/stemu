# 由调用方以 9 秒进程树期限运行。每个进程单独选择工作目录。
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d "$TMPDIR/short-XXXXXXXX")
trap 'rm -rf -- "$out"' EXIT
pids=()
for dir in lab inst hot freeze; do
    (cd "$dir" && /usr/bin/python3 -B -m unittest) >"$out/$dir.py.log" 2>&1 &
    pids+=($!)
done
bash retail/check.sh >"$out/retail.log" 2>&1 &
pids+=($!)
bash inst/check.sh >"$out/inst.log" 2>&1 &
pids+=($!)
bash hot/check.sh ext_exit >"$out/hot.log" 2>&1 &
pids+=($!)
(rustc --edition=2021 -Ccodegen-units=8 --test lab/quantity.rs -o "$out/qty" && "$out/qty" --test-threads=3) >"$out/qty.log" 2>&1 &
pids+=($!)
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1; done
cat "$out"/*.log
exit "$rc"
