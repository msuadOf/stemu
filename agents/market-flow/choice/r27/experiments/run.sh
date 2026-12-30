# 每批由外层共享锁和 294 秒进程树限时监督。不同版本输出到独立目录。
set -eu
: "${R:?需要缓存目录}" "${H:?需要 R27 脚本目录}"
export R24_SELL=pace R25_MEMORY=revalue R27_SIZE=opening PROBE="$R/base/probe"
export D="$R/$1"
case "$1" in
    base) export R26_EXIT=control; ref=both ;;
    learn) export R26_EXIT=learn; ref=learn ;;
    *) echo "未知组别 $1" >&2; exit 1 ;;
esac
cd "$H/../r20/probe"
pids=()
long_run() {
    local name=$1 binary=$2 size=$3 risk=$4 arm=$5 days=$6
    local folder="$R/long/$name"
    mkdir "$folder"
    R27_SIZE=$size R27_RISK=$risk R20=$arm "$binary" 2001 "$days" "$folder/2001.minute" > "$folder/2001.csv" 2> "$folder/2001.log" &
    pids+=($!)
}
echo "$(date -Is) $1 组并行 54 局，另跑 3 局长短对照，学习组再加 4 局直接验证"
long_run "${1}New" "$PROBE" opening original 317 40
long_run "${ref}Replay" "$PROBE" current original 317 40
long_run "${ref}Low" "$PROBE" current original 17 25
if [[ $1 == learn ]]; then
    for v in main visible; do
        risk=original
        if [[ $v == visible ]]; then risk=visible; fi
        long_run "${v}New" "$R/control/probe" opening "$risk" 317 40
        long_run "${v}Replay" "$R/control/probe" current "$risk" 317 40
    done
fi
bash batch.sh 17 317 &
pids+=($!)
sleep 2
ps --ppid $$ -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
echo "$(date -Is) $1 验收结束 $rc"
exit "$rc"
