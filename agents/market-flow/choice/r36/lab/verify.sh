set -euo pipefail
temp=$(mktemp -d "$R/tmp/reassembly-XXXXXXXX")
git worktree add -q --detach "$temp/probe" c49cddcd5
R="$temp" bash "$H/lab/prepare.sh"
for d in "$temp" "$R"; do
    (cd "$d/probe"
    export GIT_INDEX_FILE="$d/tmp-index"
    git read-tree HEAD
    git add -A -- packages/engine agents/market-flow/choice/r20/probe
    git diff --cached --binary HEAD > "$d/undo.patch")
done
# 对整棵探针树比较补丁，避免漏掉未跟踪的研究模块。
cmp "$temp/undo.patch" "$R/undo.patch"
git -C "$temp/probe" apply -R "$temp/undo.patch"
git worktree remove "$temp/probe"
echo "装配逐字节一致"
