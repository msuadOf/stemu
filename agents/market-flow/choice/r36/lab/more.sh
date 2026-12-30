set -euo pipefail
for arms in 'score_wide score_cage score_base flip_open flip_test' 'hot_base hot_bp hot_test pair combined';do
    read -ra versions <<< "$arms"
    flock "$R/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" "${versions[@]}" | tee -a "$R/log/waves"
done
