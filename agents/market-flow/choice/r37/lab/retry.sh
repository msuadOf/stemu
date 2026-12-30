# 单独重放第三批，对比原有日志，不覆盖首批证据。
set -euo pipefail
parent=$R
export R="$parent/retry"
mkdir "$R"
mkdir "$R"/{log,run}
cp "$H/lab/seeds" "$R/log/seeds"
ln -s "$parent/run/probe" "$R/run/probe"
flock "$parent/lock" timeout -k1 294 bash "$H/../r35/lab/wave.sh" cost_wait cost_combo replica | tee "$R/log/waves"
