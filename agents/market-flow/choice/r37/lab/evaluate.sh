set -euo pipefail
out=$1
shift
echo "$(date -Is) $out 市场、首笔成交、复核、跳价和重复验证各 14 路"
mkdir "$out"
pids=()
for mode in market flow; do
    /usr/bin/python3 -B "$H/lab/analyze.py" "$mode" "$R" "$out" "$@" &
    pids+=($!)
done
/usr/bin/python3 -B "$H/follow/follow.py" "$R" "$out/follow" "$@" &
pids+=($!)
if [[ " $* " == *" cost_wait "* ]];then
    /usr/bin/python3 -B "$H/lab/analyze.py" replay "$R" "$out" &
    pids+=($!)
fi
rc=0
wait "${pids[0]}" || rc=1
if ((!rc));then
    /usr/bin/python3 -B "$H/lab/analyze.py" shock "$R" "$out" "$@" &
    pids+=($!)
fi
for p in "${pids[@]:1}";do wait "$p" || rc=1;done
if ((rc));then exit 1;fi
/usr/bin/python3 -B "$H/lab/results.py" "$out" "$@"
echo "$(date -Is) 复核结束"
