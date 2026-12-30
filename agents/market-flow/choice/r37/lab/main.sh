# 完整主样本验收，每个子进程与父进程共用 294 秒期限。
set -euo pipefail
out=${1:?需要未使用的结果路径}
versions=(base cage_wide10 wait_budget intent_hold tech_div combo wait_adapt t_queue hot_base hot_wait hot_combo cost_wait cost_combo style style_combo)
flock "$R/lock" timeout -k1 294 bash -euc '
    out=$1
    shift
    echo "$(date -Is) 市场、订单、复核、重复验证各 14 路；市场完成后改为 14 路跳价核验"
    bash "$H/lab/evaluate.sh" "$out" "$@"
    /usr/bin/python3 -B "$H/lab/history_check.py" "$R" "$out" "$@"
' _ "$out" "${versions[@]}"
