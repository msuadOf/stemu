# 必须由外层共享 flock 与 timeout 监督。两价共 54 局，同时检查两份基线与延长样本。
set -eu
: "${R:?需要 R26 缓存}" "${H:?需要脚本根目录}" "${D:?需要学习缓存}"
export PROBE="$D/probe" R24_SELL=pace R25_MEMORY=revalue R26_EXIT=learn
mkdir "$R/long/learn" "$R/long/replay"
cd "$H/../r20/probe"
echo "$(date -Is) 并行 54 局矩阵、2 局 40 日、1 局原价基线"
pids=()
for arm in learn replay; do
    f="$R/long/$arm/2001"
    flag=learn
    if [[ $arm == replay ]]; then flag=control; fi
    R20=317 R26_EXIT="$flag" "$PROBE" 2001 40 "$f.minute" > "$f.csv" 2> "$f.log" &
    pids+=($!)
done
f="$R/long/replay/low"
R20=17 R26_EXIT=control "$PROBE" 2001 25 "$f.minute" > "$f.csv" 2> "$f.log" &
pids+=($!)
bash batch.sh 17 317 &
pids+=($!)
sleep 2
ps --ppid $$ -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
echo "$(date -Is) 退出学习结束 $rc"
exit "$rc"
