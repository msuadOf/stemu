# 由外层 flock 和整批 deadline 监督。每一局独立进程，避免跨组复用环境。
set -euo pipefail
v=${1:?需要实验名}
export R29_TRACE=1 R30_DETAIL=1 R30_ROSTER=1 R30_TREND=main R31_RETAIL=main R31_INST=main
export R32_KEEP=0 R32_EXIT=0 R32_HOT=1
export R33_TRIM=0 R33_STALE=0 R33_RETAIL=0 R33_HOT=1
export R34_RETAIL=0 R34_INST=0 R34_PRICE=0 R34_HOT=1 R34_GAP=0
program="$R/run/probe"
export R35_UNIT=1 R35_CAGE=0 R35_DENSITY=0 R35_RETAIL=0 R35_T=0 R35_HOT=0 R35_INST=0
case "$v" in
    roster|base) ;;
    cage_base) export R35_CAGE=1;;
    guard) export R31_RETAIL=guard;;
    retail_bp) export R31_RETAIL=guard R34_PRICE=1 R35_RETAIL=1;;
    hot_bp) export R35_HOT=1;;
    t_bp) export R35_T=1;;
    bp_offset|combo|bp4|bp10|wide4|wide10|control|cage_combo|cage_bp10|cage_wide10)
        export R31_RETAIL=guard R34_PRICE=1 R35_RETAIL=1 R35_T=1 R35_HOT=1
        case "$v" in
            combo|wide4|wide10|control|cage_combo|cage_wide10) export R35_DENSITY=1;;
        esac
        case "$v" in
            bp4|wide4) export R35_UNIT=4;;
            bp10|wide10|cage_bp10|cage_wide10) export R35_UNIT=10;;
        esac
        if [[ $v == cage_* ]]; then export R35_CAGE=1; fi;;
    retail_2x) export R35_DENSITY=1;;
    carry) export R32_HOT=0 R33_HOT=0 R34_HOT=0 R32_EXIT=1 R33_TRIM=1 R33_STALE=1 R34_INST=1 R35_INST=1;;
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
