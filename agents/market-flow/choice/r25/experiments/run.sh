# 在新缓存内运行。用同一二进制核对两份历史对照，各追加原价复跑及高价 40 日轨迹。
set -eu
: "${R:?需要 R25 缓存根}" "${H:?需要 R25 脚本路径}" "${PROBE:?需要 R25 探针}"
export D="$R/$1"
case "$1" in
    decay) control=uniform; export R24_SELL=uniform ;;
    both) control=pace; export R24_SELL=pace ;;
    *) echo "未知候选 $1" >&2; exit 1 ;;
esac
mkdir -p "$R/long" "$D"
mkdir "$R/long/$1" "$R/long/$control"
ln -s "$R/uniform/arm-17" "$D/arm-16"
ln -s "$R/uniform/arm-317" "$D/arm-316"
export R25_MEMORY=revalue
cd "$H/../r20/probe"
echo "$(date -Is) $1 并行 54 局矩阵、2 局高价延长、1 局原价复跑"
# 整批含三局复验共用一次外部超时，退出时核对每一个进程。
pids=()
for mode in "$1" "$control"; do
    f="$R/long/$mode/2001"
    flag=revalue
    if [[ $mode == "$control" ]]; then flag=original; fi
    R20=317 R25_MEMORY="$flag" "$PROBE" 2001 40 "$f.minute" > "$f.csv" 2> "$f.log" &
    pids+=($!)
done
f="$R/long/$control/low"
R20=17 R25_MEMORY=original "$PROBE" 2001 25 "$f.minute" > "$f.csv" 2> "$f.log" &
pids+=($!)
bash batch.sh 17 317 &
pids+=($!)
sleep 2
ps --ppid $$ -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
echo "$(date -Is) $1 完成，退出值 $rc"
exit "$rc"
