# 在外层独占锁和整批进程树时限下运行。每个任务有独立的模拟器进程。
set -euo pipefail
batch=${1:?需要指定 trial、core 或 web}
source "$H/lab/config.sh" combo
case "$batch" in
    trial) days=1; arms=(16); seeds=(536622037); groups=(500 2000 5000 20000);;
    core) days=3; arms=(16 316); seeds=(536622037 1397048164 1280031652); groups=(500 2000 5000);;
    web) days=1; arms=(16 316); seeds=(536622037 1397048164 1280031652); groups=(20000 web);;
    *) echo "未知规模实验 $batch" >&2; exit 1;;
esac
out="$R/ladder/$batch"
test -x "$R/run/scale"
mkdir -p "$R/ladder"
mkdir "$out"
echo "$(date -Is) $batch $((${#seeds[@]}*${#arms[@]}*${#groups[@]})) 路 $days 日"
pids=()
for n in "${groups[@]}"; do
    retail=$n
    size=small
    if [[ $n == web ]]; then retail=20000; size=web;fi
    for arm in "${arms[@]}"; do
        dir="$out/$n/arm-$arm"
        mkdir -p "$dir"
        for seed in "${seeds[@]}";do
            f="$dir/$seed"
            R20=$arm R38_RETAIL=$retail R38_FLOAT=$size "$R/run/scale" "$seed" "$days" "$f.minute" >"$f.csv" 2>"$f.log" &
            pids+=($!)
        done
    done
done
rc=0
for pid in "${pids[@]}";do wait "$pid" || rc=1; done
echo "$(date -Is) $batch 结束 $rc"
exit "$rc"
