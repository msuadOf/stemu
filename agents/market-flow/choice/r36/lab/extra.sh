set -euo pipefail
for arms in 'wait_review wait_drop t_queue replica wait_t pair_t';do
    read -ra versions <<< "$arms"
    flock "$R/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" "${versions[@]}" | tee -a "$R/log/waves"
done
