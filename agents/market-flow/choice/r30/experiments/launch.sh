# 本脚本由进程外共享锁和 deadline 调用。每组都以独立进程初始化随机流。
set -euo pipefail
: "${R:?需要设置本轮缓存目录}"
: "${H:?需要设置 R30 研究脚本绝对目录}"
probe=${PROBE:-"$R/run/combined"}
mode=${1:?需要提供诊断、名册或矩阵类型}
shift
seeds=(7 13 42 89 503 607 709 {2001..2020})
pids=()
start_arm() {
    local name=$1
    export R30_VALUE=main R30_TREND=main R30_DETAIL=0 R29_TRACE=0 R30_ROSTER=0 R30_CROSS=main
    case "$name" in
        base|review) ;;
        value) export R30_VALUE=matched;;
        trend) export R30_TREND=split;;
        permute) export R30_TREND=permute;;
        cross) export R30_CROSS=action;;
        *) echo "未定义的实验 $name" >&2; return 1;;
    esac
    local expected="$R/run/combined"
    case "$name" in
        cross|permute|review) expected="$R/run/second";;
        base) if [[ $mode == matrix ]]; then probe="$R/base/probe"; expected="$probe"; fi;;
    esac
    if [[ $probe != "$expected" || ! -x $probe ]];then
        echo "$name 需要可执行探针 $expected，实际为 $probe" >&2
        return 1
    fi
}
case "$mode" in
  roster|detail)
    for name in "$@"; do
        start_arm "$name"
        export R30_ROSTER=1
        if [[ $mode == detail ]]; then
            export R30_DETAIL=1 R29_TRACE=1
            seeds=(2001 503)
        fi
        for a in 16 316; do
            folder="$R/$mode/$name/arm-$a"
            mkdir -p "$(dirname "$folder")"
            mkdir "$folder"
            for seed in "${seeds[@]}"; do
                f="$folder/$seed"
                if [[ $mode == detail ]];then args=(25 "$f.minute");else args=(--roster);fi
                R20="$((a+1))" "$probe" "$seed" "${args[@]}" > "$f.csv" 2> "$f.log" &
                pids+=($!)
            done
        done
    done
    ((${#pids[@]}>0)) || exit 1
    echo "$(date -Is) $mode 启动 ${#pids[@]} 路 $*"
    sleep 1
    ps -p $$ --ppid $$ -o pid,nlwp,pcpu,comm
    rc=0
    for pid in "${pids[@]}";do wait "$pid" || rc=1;done
    echo "$(date -Is) $mode 结束 $rc"
    exit "$rc"
    ;;
  matrix)
    [[ $# == 1 ]]
    name=$1
    start_arm "$name"
    cd "$H/../r20/probe"
    export D="$R/$name" PROBE="$probe"
    if [[ $name == base ]];then
        exec bash batch.sh 16 316
    fi
    mkdir "$D"
    for a in 16 316;do
        test -s "$R/base/arm-$a/2001.csv"
        ln -s "$R/base/arm-$a" "$D/arm-$a"
    done
    exec bash batch.sh 17 317
    ;;
  *) echo "未知类型 $mode" >&2;exit 1;;
esac
