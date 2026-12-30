# 由外层 flock 和整批 deadline 监督。每一局独立进程，避免跨组复用环境。
set -euo pipefail
v=${1:?需要实验名}
export R29_TRACE=1 R30_DETAIL=1 R30_ROSTER=1 R30_TREND=main R31_RETAIL=main R31_INST=main
program="$R/run/probe"
case "$v" in
    sole) program="$R/run/sole";;
    roster|base) ;;
    guard) export R31_RETAIL=guard;;
    trend) export R30_TREND=split;;
    review) export R31_INST=review;;
    *) echo "未知实验 $v" >&2; exit 1;;
esac
test -x "$program"
mkdir "$R/$v"
echo "$(date -Is) $v 七种子双价共 14 路"
pids=()
for a in 16 316;do
    mkdir "$R/$v/arm-$a"
    for s in 7 13 89 503 2001 2004 2018;do
        f="$R/$v/arm-$a/$s"
        if [[ $v == roster ]];then args=(--roster);else args=(25 "$f.minute");fi
        R20=$a "$program" "$s" "${args[@]}" >"$f.csv" 2>"$f.log" &
        pids+=($!)
    done
done
rc=0
for p in "${pids[@]}";do wait "$p" || rc=1;done
echo "$(date -Is) $v 结束 $rc"
exit "$rc"
