set -euo pipefail
for arms in 'wait_budget budget_t budget_queue budget_all';do
    read -ra versions <<< "$arms"
    flock "$R/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" "${versions[@]}" | tee -a "$R/log/waves"
done
