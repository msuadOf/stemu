# 使用 R33 的完整研究树。每个本轮补丁相对同一底稿生成。
set -euo pipefail
prior="$H/../r33"
H="$prior" bash "$prior/lab/prepare.sh"
cd "$R/probe"
git apply "$H/lab/quotes.patch"
for v in gap inst retail; do
    git apply "$H/$v/$v.patch"
done
# 两个辅助模块在同一处声明，移动最后一个补丁的上下文锚点。
sed 's/^ mod r33_quantity;$/ mod r34_sale;/' "$H/hot/hot.patch" | git apply
cp "$H/lab/reprice.rs" packages/engine/src/strategy/zi_noise/reprice.rs
git apply "$H/lab/reprice.patch"
