# 在外层共享锁和限时内执行。分别重放打开与关闭诊断的相同输入。
set -eu
pids=()
for v in "$@"; do
    case "$v" in
        stress) export R24_SELL=pace R25_MEMORY=revalue R26_EXIT=learn R27_SIZE=opening R28_BUDGET=b R29_ASK=main; bin=$R/stress/probe;;
        base|trial) unset R24_SELL R25_MEMORY R26_EXIT R27_SIZE R28_BUDGET; bin=$R/base/probe; export R29_ASK=main; if [[ $v == trial ]]; then export R29_ASK=ask; fi;;
        *) echo "错误分组 $v" >&2; exit 1;;
    esac
    echo "$(date -Is) $v 两路同种子并行复算"
    for mode in trace control; do
        folder=$R/$v/$mode
        mkdir "$folder"
        flag=0
        if [[ $mode == trace ]]; then flag=1; fi
        R29_TRACE=$flag R20=317 "$bin" 2001 25 "$folder/2001.minute" > "$folder/2001.csv" 2> "$folder/2001.log" &
        pids+=($!)
    done
done
sleep 2
ps --ppid $$ -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
echo "$(date -Is) 重放结束 $rc"
exit "$rc"
