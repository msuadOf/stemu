# 外层 flock 和进程树 294 秒期限。三组复算互不共享中间输出。
set -euo pipefail
out=$1
shift
echo "$(date -Is) 市场、首成和路径各 14 路，合计 42 路"
mkdir "$out/paths"
pids=()
if [[ " $* " == *" wait_budget "* ]]; then
    echo "另 14 路检验三组评分日志和一次重复实验"
    /usr/bin/python3 -B "$H/lab/replay.py" "$R" "$out/replay.csv" score_base=base score_wide=wide10 score_cage=cage_wide10 replica=wait_adapt &
    pids+=($!)
fi
(/usr/bin/python3 -B "$H/../r35/lab/measure.py" "$R" "$out/final" "$@" && /usr/bin/python3 -B "$H/../r35/lab/shocks.py" "$R" "$out/final" "$out/final") &
pids+=($!)
/usr/bin/python3 -B "$H/flows/flows.py" "$R" "$out/fill" "$@" &
pids+=($!)
/usr/bin/python3 -B "$H/lab/tail.py" "$R" "$out/paths" "$@" &
pids+=($!)
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1; done
if ((rc));then exit "$rc";fi
/usr/bin/python3 -B "$H/lab/compare.py" "$out/final" "$out/fill" "$out/comparison"
echo "$(date -Is) 对账完成"
