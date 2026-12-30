# 外层用 flock 和 294 秒进程树期限。只读现有回放，四组独立并行核对研究分支提交的小表。
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d "$TMPDIR/verify-XXXXXXXX")
echo "复核输出 $out，散户 14 路、游资 14 路、机构 14 路、断档 2 路"
pids=()
for file in retail/repeat hot/personal inst/review gap/gap; do
    part=${file%/*}
    (/usr/bin/python3 -B "$file.py" "$R" "$out/$part" && diff -r "$part/results" "$out/$part") >"$out/$part.log" 2>&1 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1; done
cat "$out"/*.log
if ((rc)); then exit "$rc"; fi
/usr/bin/python3 -B lab/demand.py "$R" "$out/demand"
/usr/bin/python3 -B lab/retry.py "$R" "$out/demand"
/usr/bin/python3 -B lab/windows.py "$R" "$out"
diff -r results/demand "$out/demand"
cmp results/matched.csv "$out/matched.csv"
for v in market paired effects rates scores persistence; do
    cmp "results/$v.csv" "$R/results/$v.csv"
done
echo "复核一致"
