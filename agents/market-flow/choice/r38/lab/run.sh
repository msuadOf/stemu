set -euo pipefail
parent=$R
run_wave(){
    local sample=$1
    shift
    local root=$parent
    if [[ $sample == confirm ]]; then root="$parent/confirm";fi
    R="$root" R37_SAMPLE="$sample" flock "$parent/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" "$@" | tee -a "$root/log/waves"
}
run_wave seeds combo guard_only queue_only t_cost_guard auction_reason
run_wave confirm combo guard_only t_cost_guard
run_wave confirm queue_only auction_reason cost_combo both_cost combined
run_wave seeds wait_budget auction_wait t_wait
run_wave seeds cost_combo both_cost combined
