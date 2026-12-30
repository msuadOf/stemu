set -euo pipefail
for arms in 'wait_adapt wait_open t_adapt t_open inst_test';do
    read -ra versions <<< "$arms"
    flock "$R/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" "${versions[@]}" | tee -a "$R/log/waves"
done
