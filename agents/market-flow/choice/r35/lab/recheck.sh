# 使用外层互斥锁和 294 秒整批期限，从现有原始日志复核。
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d "$TMPDIR/recheck-XXXXXXXX")
echo "$out 四条研究线各 14 路，共 56 路"
pids=()
for file in retail/compare_retail hot/mutual inst/carry zeros/silence; do
    part=${file%/*}
    args=("$R" "$out/$part")
    if [[ $part == hot ]]; then args+=(base hot_bp bp_offset retail_2x combo); fi
    if [[ $part == zeros ]]; then args=("$R" "$out/details" "$out/zeros"); fi
    (/usr/bin/python3 -B "$file.py" "${args[@]}" && diff -r "$part/results" "$out/$part") >"$out/$part.log" 2>&1 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1; done
cat "$out"/*.log
if ((rc)); then exit "$rc"; fi
diff -r "$out/details" "$R/zeros-output"
echo "四线复算一致"
