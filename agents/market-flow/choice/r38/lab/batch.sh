# 每组 14 个独立进程，受 wave.sh 的锁及同一进程树期限监督。
set -euo pipefail
v=${1:?实验名称}
source "$H/lab/config.sh" "$v"
test -x "$R/run/probe"
cmp "$R/log/seeds" "$H/../r37/lab/$R37_SAMPLE"
read -ra seeds <"$R/log/seeds"
test "${#seeds[@]}" = 7
mkdir "$R/$v"
echo "$(date -Is) $v 14 路"
pids=()
for arm in 16 316;do
    mkdir "$R/$v/arm-$arm"
    for seed in "${seeds[@]}";do
        f="$R/$v/arm-$arm/$seed"
        R20="$arm" "$R/run/probe" "$seed" 25 "$f.minute" >"$f.csv" 2>"$f.log" &
        pids+=($!)
    done
done
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1; done
echo "$(date -Is) $v 结束 $rc"
exit "$rc"
