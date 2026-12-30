# 逐目录隔离导入，外层共用 9 秒进程树期限。
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d "$TMPDIR/check-XXXXXXXX")
trap 'rm -rf -- "$out"' EXIT
pids=()
for dir in lab flip trade inst hot flows wait gallery; do
    (cd "$dir" && /usr/bin/python3 -B -m unittest) >"$out/$dir.py.log" 2>&1 &
    pids+=($!)
done
for dir in flip hot inst trade wait; do
    bash "$dir/check.sh" >"$out/$dir.log" 2>&1 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}";do wait "$p" || rc=1;done
cat "$out"/*.log
exit "$rc"
