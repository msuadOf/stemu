# 仿真和独立分析分批运行，所有进程树共用同一长验收锁。
set -eu
for v in a b; do
    d="$R/$v"
    flock "$R/lock" timeout -k1 294 bash "$H/experiments/run.sh" "$v" > "$d/batch.log" 2>&1
    tail -2 "$d/batch.log"
    echo "$(date -Is) $v 24 路复核"
    flock "$R/lock" timeout -k1 294 python3 -B "$H/../r20/metrics/metrics.py" "$d" > "$d/metrics.log" 2>&1
    flock "$R/lock" timeout -k1 294 python3 -B "$H/../r22/risk/risk.py" "$d" > "$d/risk.log" 2>&1
    touch "$d/risk.done"
    flock "$R/lock" timeout -k1 294 python3 -B "$H/../r26/tail/tail.py" matrix "$d" "$d/tail" > "$d/tail.log" 2>&1
    echo "$(date -Is) $v 复核结束"
done
