# 每个样本批次用 flock 和 294 秒进程树时限监督。R37 base 仅用来校验财报尺度。
set -euo pipefail
export R37_SAMPLE=${1:?需要指定样本}
root="$R"
p="$H/../r37"
versions=(base combo guard_only queue_only t_cost_guard auction_reason cost_combo both_cost combined)
case "$1" in
    seeds) versions+=(wait_budget auction_wait t_wait);;
    confirm) root="$R/confirm";;
    *) echo "未知样本 $1" >&2;exit 1;;
esac
cmp "$root/log/seeds" "$p/lab/$1"
out="$root/all"
mkdir "$out"
echo "$(date -Is) $out 成交、订单、反手和重放各 14 路，成交复核后启动 14 路跳价检查"
pids=()
for mode in market flow; do
    /usr/bin/python3 -B "$p/lab/analyze.py" "$mode" "$root" "$out" "${versions[@]}" &
    pids+=($!)
done
/usr/bin/python3 -B "$p/follow/follow.py" "$root" "$out/follow" "${versions[@]}" &
pids+=($!)
/usr/bin/python3 -B "$H/lab/report.py" replay "$R" "$1" &
pids+=($!)
rc=0
wait "${pids[0]}" || rc=1
if ((!rc));then
    /usr/bin/python3 -B "$p/lab/analyze.py" shock "$root" "$out" "${versions[@]}" &
    pids+=($!)
fi
for pid in "${pids[@]:1}";do wait "$pid" || rc=1;done
if ((rc));then exit 1;fi
/usr/bin/python3 -B "$H/lab/report.py" summary "$R" "$1" "${versions[@]}"
echo "$(date -Is) 复核完成"
/usr/bin/python3 -B "$H/lab/tails.py" "$out"
