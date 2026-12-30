set -euo pipefail
for arms in 'roster' 'combo exit_fixed remember' 'keep veto memory' 'base ext_book ext_exit personal' 'retry plain_retry exit_guard'; do
    read -ra versions <<< "$arms"
    flock "$R/lock" timeout -k1 294 bash "$H/lab/wave.sh" "${versions[@]}" | tee -a "$R/log/waves"
done
