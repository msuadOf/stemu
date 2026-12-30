set -euo pipefail
versions=(base wide10 cage_wide10 bp_offset remember wait_adapt wait_open t_adapt t_open inst_test flip_test flip_open hot_base hot_bp hot_test pair combined)
versions+=(wait_t pair_t wait_review wait_drop t_queue wait_budget budget_t budget_queue budget_all)
flock "$R/lock" timeout -k1 294 bash "$H/lab/evaluate.sh" "$1" "${versions[@]}"
