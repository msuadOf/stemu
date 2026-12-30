# 外层用 flock 和共享 294 秒 deadline。每进程一局，三个版本同一二进制。
set -eu
: "${R:?缺少缓存目录}" "${H:?缺少脚本目录}"
case "$1" in a|b) ;; *) echo "未知组别 $1" >&2; exit 1 ;; esac
export R24_SELL=pace R25_MEMORY=revalue R26_EXIT=learn R27_SIZE=opening R28_BUDGET=$1
export D="$R/$1" PROBE="$R/a/probe"
cd "$H/../r20/probe"
pids=()
long_run() {
    local folder="$R/long/$1"
    mkdir "$folder"
    R28_BUDGET=$2 R20=$3 "$PROBE" 2001 "$4" "$folder/2001.minute" > "$folder/2001.csv" 2> "$folder/2001.log" &
    pids+=($!)
}
echo "$(date -Is) $1 并发 54 局矩阵及 1 局长对照，a 另加 2 局历史复现"
long_run "$1" "$1" 317 40
if [[ $1 == a ]]; then
    long_run replay opening 317 40
    long_run low opening 17 25
fi
bash batch.sh 17 317 &
pids+=($!)
sleep 2
ps --ppid $$ -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
echo "$(date -Is) $1 验收结束 $rc"
exit "$rc"
