# 由外层 flock 和整批 deadline 监督。每一局独立进程，避免跨组复用环境。
set -euo pipefail
v=${1:?需要实验名}
export R29_TRACE=1 R30_DETAIL=1 R30_ROSTER=1 R30_TREND=main R31_RETAIL=main R31_INST=main
export R32_KEEP=0 R32_EXIT=0 R32_HOT=1
export R33_TRIM=0 R33_STALE=0 R33_RETAIL=0 R33_HOT=1
export R34_RETAIL=0 R34_INST=0 R34_PRICE=0 R34_HOT=1 R34_GAP=0
program="$R/run/probe"
export R35_UNIT=1 R35_CAGE=0 R35_DENSITY=0 R35_RETAIL=0 R35_T=0 R35_HOT=0 R35_INST=0
export R36_SCORE=1 R36_FLIP=0 R36_WAIT=0 R36_T=0 R36_HOT=0 R36_INST=0
export R37_INTENT=0 R37_TECH=0 R37_SHOCK=0 R37_STYLE=0
case "$v" in
    base|hot_base|roster) ;;
    cage_wide10|wait_budget|intent_hold|tech_div|combo|wait_adapt|t_queue|hot_wait|hot_combo|cost_wait|style|style_combo|cost_combo|tech_only|wide10|wide_tech|replica)
        export R31_RETAIL=guard R34_PRICE=1 R35_RETAIL=1 R35_T=1 R35_HOT=1 R35_DENSITY=1 R35_UNIT=10 R35_CAGE=1;;
    *) echo "未知实验 $v" >&2; exit 1;;
esac
case "$v" in
    wide10|wide_tech) export R35_CAGE=0;;
    wait_adapt) export R36_WAIT=1;;
    wait_budget|intent_hold|tech_div|combo|t_queue|hot_wait|hot_combo|cost_wait|style|style_combo|cost_combo|replica) export R36_WAIT=4;;
esac
case "$v" in intent_hold|*combo) export R37_INTENT=1;; esac
case "$v" in tech_div|tech_only|wide_tech|style|*combo) export R37_TECH=1;; esac
case "$v" in style|style_combo) export R37_STYLE=1;; esac
case "$v" in t_queue) export R36_T=2;; hot_*) export R36_HOT=1;; cost_*) export R37_SHOCK=1;; esac
case "${2-run}" in
    config) env | grep -E '^R(29|3[0-7])_' | sort; exit 0;;
    run)
        arms=(16 316)
        sample=${R37_SAMPLE-seeds}
        case "$sample" in seeds|confirm) ;; *) exit 1;; esac
        cmp "$H/lab/$sample" "$R/log/seeds"
        read -ra seeds < "$H/lab/$sample"
        dir="$R/$v";;
    old) arms=(16 316); seeds=(2001 2004); dir="$R/old/$v";;
    *) exit 1;;
esac
test -x "$program"
mkdir "$dir"
echo "$(date -Is) $v 共 $((${#seeds[@]} * ${#arms[@]})) 路"
pids=()
for a in "${arms[@]}";do
    mkdir "$dir/arm-$a"
    for s in "${seeds[@]}";do
        f="$dir/arm-$a/$s"
        if [[ $v == roster ]];then args=(--roster);else args=(25 "$f.minute");fi
        R20=$a "$program" "$s" "${args[@]}" >"$f.csv" 2>"$f.log" &
        pids+=($!)
    done
done
rc=0
for p in "${pids[@]}";do wait "$p" || rc=1;done
echo "$(date -Is) $v 结束 $rc"
exit "$rc"
