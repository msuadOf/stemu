# 沿用 R28 B 的五个开关，重放两套名义价格下的实际估值输入。
set -eu
export R24_SELL=pace R25_MEMORY=revalue R26_EXIT=learn R27_SIZE=opening R28_BUDGET=b R30_DETAIL=1 R29_TRACE=1
echo "$(date -Is) R28 B 双档 2 路高价与原价追踪"
pids=()
for a in 16 316;do
    f="$R/detail/stress/arm-$a/2001"
    mkdir -p "$R/detail/stress"
    mkdir "$(dirname "$f")"
    R20=$((a+1)) "$R/run/stress" 2001 25 "$f.minute" > "$f.csv" 2> "$f.log" &
    pids+=($!)
done
sleep 2
ps -p $$ --ppid $$ -o pid,nlwp,pcpu,comm
rc=0;for pid in "${pids[@]}";do wait "$pid"||rc=1;done;exit "$rc"
