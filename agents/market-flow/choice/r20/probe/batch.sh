# 由外层 flock 和共享 timeout 监督。一次可运行一个或多个独立分组。
set -eu
: "${D:?必须指定缓存根目录}" "${PROBE:?必须指定探针路径}"
(( $# > 0 )) || { echo "至少指定一个实验组" >&2; exit 1; }
seeds=(7 13 42 89 503 607 709 {2001..2020})
echo "$(date -Is) 每组 ${#seeds[@]} 进程，每局 25 个交易日，组别 $*"
for arm in "$@"; do
    case "$arm" in 16|17|316|317) ;; *) echo "未知分组 $arm" >&2; exit 1;; esac
    mkdir "$D/arm-$arm"
done
pids=()
for arm in "$@"; do
    for seed in "${seeds[@]}"; do
        f="$D/arm-$arm/$seed"
        R20="$arm" "$PROBE" "$seed" 25 "$f.minute" > "$f.csv" 2> "$f.log" &
        pids+=($!)
    done
done
sleep 2
ps -p $$ --ppid $$ -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
echo "$(date -Is) 结束 $* $rc"
exit "$rc"
