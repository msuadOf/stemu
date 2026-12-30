# 第二轮只加评分、成本压力与在手股数细分，配对复核控制组。
set -eu
pids=()
for v in stress base; do
    dir="$R/$v/detail"
    if [[ $v == stress ]];then
        export R24_SELL=pace R25_MEMORY=revalue R26_EXIT=learn R27_SIZE=opening R28_BUDGET=b
    else
        unset R24_SELL R25_MEMORY R26_EXIT R27_SIZE R28_BUDGET
    fi
    echo "$(date -Is) $v 并行明细复核"
    R29_ASK=main R29_TRACE=1 R20=317 "$dir/probe" 2001 25 "$dir/2001.minute" > "$dir/2001.csv" 2> "$dir/2001.log" &
    pids+=($!)
done
sleep 2
ps --ppid $$ -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}";do wait "$pid" || rc=1; done
echo "$(date -Is) 明细结束 $rc"
exit "$rc"
