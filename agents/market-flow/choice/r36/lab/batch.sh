# 由外层 flock 和整批 deadline 监督。每一局独立进程，避免跨组复用环境。
set -euo pipefail
v=${1:?需要实验名}
export R29_TRACE=1 R30_DETAIL=1 R30_ROSTER=1 R30_TREND=main R31_RETAIL=main R31_INST=main
export R32_KEEP=0 R32_EXIT=0 R32_HOT=1
export R33_TRIM=0 R33_STALE=0 R33_RETAIL=0 R33_HOT=1
export R34_RETAIL=0 R34_INST=0 R34_PRICE=0 R34_HOT=1 R34_GAP=0
program="$R/run/probe"
export R35_UNIT=1 R35_CAGE=0 R35_DENSITY=0 R35_RETAIL=0 R35_T=0 R35_HOT=0 R35_INST=0
export R36_SCORE=0 R36_FLIP=0 R36_WAIT=0 R36_T=0 R36_HOT=0 R36_INST=0
case "$v" in
    inst_test) export R32_HOT=0 R33_HOT=0 R34_HOT=0 R32_EXIT=1 R33_TRIM=1 R33_STALE=1 R34_INST=1 R36_INST=1;;
    score_base|hot_base) ;;
    hot_bp) export R31_RETAIL=guard R34_PRICE=1 R35_RETAIL=1 R35_T=1 R35_HOT=1;;
    budget_t|budget_queue|budget_all|replica|wait_budget|wait_review|wait_drop|t_queue|score_wide|score_cage|flip_test|flip_open|wait_adapt|wait_open|t_adapt|t_open|hot_test|pair|wait_t|pair_t|combined)
        export R31_RETAIL=guard R34_PRICE=1 R35_RETAIL=1 R35_T=1 R35_HOT=1 R35_DENSITY=1 R35_UNIT=10
        case "$v" in score_wide|*_open) ;; *) export R35_CAGE=1;; esac;;
    *) echo "未知实验 $v" >&2; exit 1;;
esac
case "$v" in score_*|flip_*) export R36_SCORE=1;; esac
case "$v" in flip_*|pair|pair_t|combined) export R36_FLIP=1;; esac
case "$v" in wait_*|pair|pair_t|combined) export R36_WAIT=1;; esac
case "$v" in t_*|wait_t|pair_t|combined) export R36_T=1;; esac
case "$v" in hot_*|combined) export R36_HOT=1;; esac
case "$v" in wait_budget) export R36_WAIT=4;; wait_review) export R36_WAIT=2;; wait_drop) export R36_WAIT=3;; replica) export R36_WAIT=1;; t_queue) export R36_T=2;; esac
case "$v" in budget_t) export R36_WAIT=4 R36_T=1;; budget_queue) export R36_WAIT=4 R36_T=2;; budget_all) export R36_WAIT=4 R36_T=1 R36_FLIP=1 R36_HOT=1;; esac
test -x "$program"
mkdir "$R/$v"
echo "$(date -Is) $v 七种子双价共 14 路"
pids=()
for a in 16 316;do
    mkdir "$R/$v/arm-$a"
    for s in 7 13 89 503 2001 2004 2018;do
        f="$R/$v/arm-$a/$s"
        args=(25 "$f.minute")
        R20=$a "$program" "$s" "${args[@]}" >"$f.csv" 2>"$f.log" &
        pids+=($!)
    done
done
rc=0
for p in "${pids[@]}";do wait "$p" || rc=1;done
echo "$(date -Is) $v 结束 $rc"
exit "$rc"
