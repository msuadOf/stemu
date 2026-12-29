# 在同一共享截止时间内并行跑全部样本。组名可带后缀以作重复验证。
set -eu
bin=${1:?缺探针}
shift
(( $# > 0 )) || { echo 缺少实验组 >&2; exit 1; }
seeds=(7 13 42 89 503 607 709 2001 2002 2003 2004 2005)
echo "$(date -Is) 组别 $*，每组 ${#seeds[@]} 路，每种子 5 日"
pids=()
for name in "$@"; do
    mode=${name%%-*}
    case "$mode" in dual|real|simple|passive) ;; *) echo "组名无效 $name" >&2; exit 1 ;; esac
    mkdir "$D/$name"
    for s in "${seeds[@]}"; do
        "$bin" "$mode" "$s" 5 "$D/$name" > "$D/$name/$s.log" 2>&1 &
        pids+=($!)
    done
done
sleep 1
ps -p $$ --ppid $$ -o pid,nlwp,pcpu,comm
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
echo "$(date -Is) 结束 $* $rc"
exit "$rc"
