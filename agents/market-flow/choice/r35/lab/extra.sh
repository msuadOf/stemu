set -euo pipefail
for arms in 'control cage_base cage_combo' 'bp4 bp10 wide4 wide10' 'cage_bp10 cage_wide10'; do
    read -ra versions <<< "$arms"
    flock "$R/lock" timeout -k1 294 bash "$H/lab/wave.sh" "${versions[@]}" | tee -a "$R/log/waves"
done
