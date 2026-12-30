# 调用方对所有短测共用 9 秒进程树期限，各组使用独立临时目录。
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d "$TMPDIR/short-XXXXXXXX")
trap 'rm -rf -- "$out"' EXIT
pids=()
for dir in lab hot inst zeros gallery; do
    (cd "$dir" && /usr/bin/python3 -B -m unittest) >"$out/$dir.py.log" 2>&1 &
    pids+=($!)
done
for dir in retail hot inst trade; do
    bash "$dir/check.sh" >"$out/$dir.log" 2>&1 &
    pids+=($!)
done
for unit in density distance; do
    (rustc --edition=2021 -Ccodegen-units=4 --test "lab/$unit.rs" -o "$out/$unit" && "$out/$unit" --test-threads=3) >"$out/$unit.log" 2>&1 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1; done
cat "$out"/*.log
exit "$rc"
