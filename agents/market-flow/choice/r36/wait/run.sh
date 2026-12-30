# 外层统一使用 flock 和 294 秒进程树期限。两项各 14 路，分别复查成交和决策。
set -euo pipefail
cd "$(dirname "$0")"
out=${1:?需要空白输出路径}
mkdir "$out"
versions=(wide10 cage_wide10 wait_open wait_adapt wait_review wait_drop wait_budget)
echo "七组双价共 98 局，两项各 14 路"
/usr/bin/python3 -B review.py "$R" "$out/review" "${versions[@]}" &
pid=$!
rc=0
/usr/bin/python3 -B gap.py "$R" "$out" "${versions[@]}" || rc=1
wait "$pid" || rc=1
exit "$rc"
