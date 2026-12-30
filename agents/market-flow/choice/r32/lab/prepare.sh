# 先应用 R31 的同尺度夹具与观测，再叠加三个相互独立的 R32 开关。
set -euo pipefail
prior="$H/../r31"
H="$prior" bash "$prior/lab/prepare.sh" base
cd "$R/probe"
for v in keep exit hot;do
    git apply "$H/$v/$v.patch"
done
