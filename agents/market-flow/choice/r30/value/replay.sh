# 只回放每局首日。调用方用 flock 和共享 294 秒 deadline 监督整批。
set -euo pipefail
: "${R:?需要 R30 缓存目录}"
: "${T:?需要新的输出目录}"
export R30_VALUE=main R30_TREND=main R30_DETAIL=1 R29_TRACE=0 R30_ROSTER=0 R30_CROSS=main
seeds=(7 13 42 89 503 607 709 {2001..2020})
mkdir "$T/day1"
pids=()
echo "$(date -Is) 54 路回放主线首日财报与个人估值"
for a in 16 316;do
    mkdir "$T/day1/arm-$a"
    for seed in "${seeds[@]}";do
        f="$T/day1/arm-$a/$seed"
        R20=$((a+1)) "$R/run/combined" "$seed" 1 "$f.minute" > "$f.csv" 2> "$f.log" &
        pids+=($!)
    done
done
sleep 1
ps -p "$$" --ppid "$$" -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}";do wait "$pid" || rc=1;done
echo "$(date -Is) 首日复核退出 $rc"
exit "$rc"
