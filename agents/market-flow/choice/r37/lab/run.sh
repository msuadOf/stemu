set -euo pipefail
for arms in 'base cage_wide10 wait_budget intent_hold tech_div combo' 'wait_adapt t_queue hot_base hot_wait hot_combo' 'cost_wait cost_combo replica' 'style style_combo';do
    read -ra versions <<< "$arms"
    flock "$R/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" "${versions[@]}" | tee -a "$R/log/waves"
done
flock "$R/lock" timeout -k1 294 bash "$H/lab/old.sh"
