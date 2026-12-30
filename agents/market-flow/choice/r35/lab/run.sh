set -euo pipefail
for arms in 'roster' 'base bp_offset retail_2x combo' 'carry hot_bp t_bp retail_bp guard'; do
    read -ra versions <<< "$arms"
    flock "$R/lock" timeout -k1 294 bash "$H/lab/wave.sh" "${versions[@]}" | tee -a "$R/log/waves"
done
