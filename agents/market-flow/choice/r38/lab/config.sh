export R29_TRACE=1 R30_DETAIL=1 R30_ROSTER=1 R30_TREND=main R31_RETAIL=main R31_INST=main
export R32_KEEP=0 R32_EXIT=0 R32_HOT=1
export R33_TRIM=0 R33_STALE=0 R33_RETAIL=0 R33_HOT=1
export R34_RETAIL=0 R34_INST=0 R34_PRICE=0 R34_HOT=1 R34_GAP=0
export R31_RETAIL=guard R34_PRICE=1 R35_RETAIL=1 R35_T=1 R35_HOT=1 R35_DENSITY=1 R35_UNIT=10 R35_CAGE=1 R35_INST=0
export R36_SCORE=1 R36_FLIP=0 R36_WAIT=4 R36_T=0 R36_HOT=0 R36_INST=0
export R37_INTENT=1 R37_TECH=1 R37_SHOCK=0 R37_STYLE=0
export R38_RETAIL=500 R38_FLOAT=small R38_GUARD=0 R38_QUEUE=0 R38_AUCTION=0
case "${1:?需要组名}" in
    combo) ;;
    guard_only) export R38_GUARD=1;;
    queue_only) export R38_QUEUE=1;;
    cost_combo) export R37_SHOCK=1;;
    auction_reason) export R38_AUCTION=1;;
    t_cost_guard|both_cost|combined|t_wait) export R38_GUARD=1 R38_QUEUE=1;;
    wait_budget|auction_wait) ;;
    *) echo "未知组 $1" >&2; return 1;;
esac
case "$1" in wait_budget|auction_wait|t_wait) export R37_INTENT=0 R37_TECH=0;; esac
case "$1" in combined|auction_wait) export R38_AUCTION=1;; both_cost) export R37_SHOCK=1;; esac
