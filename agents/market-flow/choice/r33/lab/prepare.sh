# 在独立且干净的研究树装配，R32 只作为研究前置，不修改其存档。
set -euo pipefail
prior="$H/../r32"
H="$prior" bash "$prior/lab/prepare.sh"
cd "$R/probe"
cp "$H/lab/quantity.rs" packages/engine/src/runtime/group/r33_quantity.rs
git apply "$H/lab/projection.patch"
for v in inst hot retail; do
    git apply "$H/$v/$v.patch"
done
# 非负分复核使用独立开关值 2，原有 0 和 1 两条路径保持原逻辑。
git apply "$H/lab/withdraw.patch"
git apply "$H/lab/risk.patch"
