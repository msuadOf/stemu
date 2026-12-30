# 由外层 flock 和整批 deadline 监督。每一局独立进程，避免跨组复用环境。
set -euo pipefail
v=${1:?需要实验名}
export R29_TRACE=1 R30_DETAIL=1 R30_ROSTER=1 R30_TREND=main R31_RETAIL=main R31_INST=main
export R32_KEEP=0 R32_EXIT=0 R32_HOT=0
export R33_TRIM=0 R33_STALE=0 R33_RETAIL=0 R33_HOT=0
program="$R/run/probe"
case "$v" in
    keep) export R32_KEEP=1;;
    keep_review) export R32_KEEP=1 R33_RETAIL=1;;
    exit_noval) export R32_EXIT=1;;
    ext_book) export R32_HOT=1;;
    roster|base) ;;
    trim_step) export R32_EXIT=1 R33_TRIM=1;;
    stale_plan) export R32_EXIT=1 R33_STALE=1;;
    risk_only) export R33_STALE=3;;
    risk_stress) export R32_EXIT=1 R33_STALE=3;;
    withdraw_only) export R33_STALE=2;;
    withdraw_stress) export R32_EXIT=1 R33_STALE=2;;
    exit_fixed) export R32_EXIT=1 R33_TRIM=1 R33_STALE=1;;
    ext_exit) export R32_HOT=1 R33_HOT=1;;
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
