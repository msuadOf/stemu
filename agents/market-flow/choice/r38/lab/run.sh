set -euo pipefail
parent=$R
run_wave(){
    local sample=$1
    shift
    local root=$parent
    if [[ $sample == confirm ]]; then root="$parent/confirm";fi
    R="$root" R37_SAMPLE="$sample" flock "$parent/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" "$@" | tee -a "$root/log/waves"
}
for sample in seeds confirm;do
    run_wave "$sample" combo guard_only queue_only t_cost_guard auction_reason
done
run_wave seeds cost_combo both_cost combined wait_budget auction_wait t_wait
run_wave confirm cost_combo both_cost combined
