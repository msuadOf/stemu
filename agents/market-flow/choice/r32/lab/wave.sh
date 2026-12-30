# 外层对整个批次加锁并施加 294 秒进程树期限。每个 arm 固定七种子双价并行。
set -euo pipefail
test "$#" -gt 0
echo "$(date -Is) 本批 $* 共 $(($# * 14)) 路"
pids=()
for v in "$@";do
    bash "$H/lab/batch.sh" "$v" > "$R/log/$v" 2>&1 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1;done
echo "$(date -Is) 结束 $rc"
exit "$rc"
