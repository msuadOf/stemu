# 逐价档补全 25 日全量记录，在与日线验收相同的独立开关下重放。
set -eu
v=$1
a=$2
case "$a" in 16|316) ;; *) exit 1;; esac
probe="$R/run/second"
export R29_ASK=main R30_VALUE=main R30_TREND=main R30_CROSS=main R30_DETAIL=1 R29_TRACE=1 R30_ROSTER=1
case "$v" in
    base) ;;
    ask) export R29_ASK=ask; probe="$R/run/ask";;
    value) export R30_VALUE=matched;;
    cross) export R30_CROSS=action;;
    *) echo "未知分组 $v" >&2; exit 1;;
esac
test -x "$probe"
target="$R/complete/$v/arm-$a"
mkdir -p "$(dirname "$target")"
mkdir "$target"
seeds=(7 13 42 89 503 607 709 {2001..2020})
echo "$(date -Is) $v $a 全量诊断 ${#seeds[@]} 路"
pids=()
for seed in "${seeds[@]}"; do
    f="$target/$seed"
    R20=$((a+1)) "$probe" "$seed" 25 "$f.minute" > "$f.csv" 2> "$f.log" &
    pids+=($!)
done
sleep 1
ps -p $$ --ppid $$ -o pid,nlwp,pcpu,comm
rc=0; for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
echo "$(date -Is) $v $a 诊断结束 $rc"
exit "$rc"
