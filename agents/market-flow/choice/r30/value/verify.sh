# 从两轮原始日志重建 CSV，不在引擎内产生任何报价。调用方用共享锁和进程树 deadline 监督。
set -euo pipefail
: "${R:?需要 R30 缓存目录}" "${T:?需要首日回放目录}" "${OUT:?需要尚不存在的输出目录}"
if [[ -e "$OUT" ]]; then echo "输出目录已经存在 $OUT" >&2; exit 1; fi
verify_logs(){
    echo "$(date -Is) 复核 $*"
    /usr/bin/python3 -B "$@" &
    local pid=$!
    sleep 0.3
    # 快任务可能已结束，始终保留监督进程，同时必须等待并检查实际任务的退出码。
    ps -p "$$,$pid" --ppid "$pid" -o pid,nlwp,pcpu,comm
    wait "$pid"
}
echo "$(date -Is) 依次使用 10、16、16、2、16 路，共享同一批 deadline"
verify_logs detail.py "$R" "$OUT" base value stress
verify_logs first_day.py "$R" "$T" "$OUT"
verify_logs audit.py "$R" "$OUT/snapshots.csv" base matched
verify_logs blend.py "$R" "$OUT"
verify_logs full.py "$R" "$OUT"
echo "$(date -Is) 复核通过"
