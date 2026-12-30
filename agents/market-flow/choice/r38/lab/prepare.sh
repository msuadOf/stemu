set -euo pipefail
H="$H/../r37" bash "$H/../r37/lab/prepare.sh"
cd "$R/probe"
for part in scale queue guard auction; do
    git apply "$H/$part/$part.patch"
done
bash "$H/trace/prepare.sh" packages/engine/src/runtime/group.rs
