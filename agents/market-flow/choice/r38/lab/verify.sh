# 检出和装配放在短验证之前，避免 Git 检出和冷缓存等待占用普通测试期限。
set -euo pipefail
temp=${1:?需给出独立重装目录}
test "$temp" != "$R"
pids=()
for d in "$temp" "$R"; do
    (cd "$d/probe"
    test "$(git rev-parse HEAD)" = "$(git rev-parse c49cddcd5)"
    git ls-files -mo --exclude-standard -z -- packages/engine agents/market-flow/choice/r20/probe > "$d/selected"
    export GIT_INDEX_FILE="$d/verify-local-index"
    git read-tree HEAD
    git add -A --pathspec-from-file="$d/selected" --pathspec-file-nul
    git diff --cached --binary HEAD > "$d/undo.patch") &
    pids+=($!)
done
rc=0
for pid in "${pids[@]}";do wait "$pid" || rc=1;done
if ((rc)); then exit 1;fi
test -s "$R/undo.patch"
cmp "$temp/undo.patch" "$R/undo.patch"
echo "装配逐字节一致"
