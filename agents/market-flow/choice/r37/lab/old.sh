set -euo pipefail
mkdir "$R/old"
echo "$(date -Is) 双价旧样本回放 40 路"
pids=()
for v in base wide10 wide_tech cage_wide10 wait_adapt wait_budget tech_only tech_div combo cost_wait; do
    bash "$H/lab/batch.sh" "$v" old > "$R/log/old-$v" 2>&1 &
    pids+=($!)
done
rc=0
for p in "${pids[@]}";do wait "$p" || rc=1;done
exit "$rc"
