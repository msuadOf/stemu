# 仅在首轮主样本结果已得后执行，独立根目录与种子，复用同一批次锁。
set -euo pipefail
parent=$R
export R="$parent/confirm" R37_SAMPLE=confirm
mkdir -p "$R"/{log,run}
cp "$H/lab/confirm" "$R/log/seeds"
ln -s "$parent/run/probe" "$R/run/probe"
versions=(base cage_wide10 wait_budget intent_hold tech_div combo cost_combo)
for group in "base cage_wide10 wait_budget combo" "intent_hold tech_div cost_combo";do
    read -ra names <<< "$group"
    flock "$parent/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" "${names[@]}" | tee -a "$R/log/waves"
done
flock "$parent/lock" timeout -k1 294 bash "$H/lab/evaluate.sh" "$R/all" "${versions[@]}" > "$R/log/all" 2>&1
