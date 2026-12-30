set -euo pipefail
prior="$H/../r34"
H="$prior" bash "$prior/lab/prepare.sh"
cd "$R/probe"
mkdir -p packages/engine/src/session/attention
cp "$H/lab/density.rs" packages/engine/src/session/attention/r35.rs
git apply "$H/lab/density.patch"
for part in inst hot trade retail; do git apply "$H/$part/$part.patch"; done
cp "$H/lab/distance.rs" packages/engine/src/r35_distance.rs
git apply "$H/lab/extra.patch"
