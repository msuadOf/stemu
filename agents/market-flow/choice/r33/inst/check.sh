# 在独立缓存中只编译实际补丁的股数和旧计划复核函数。
set -euo pipefail
cd "$(dirname "$0")"
source_dir="$PWD"
mkdir -p "$R/tmp/inst"
run=$(mktemp -d "$R/tmp/inst/check-XXXXXXXX")
cd "$run"
file=packages/engine/src/session/decision_chain/r33.rs
git apply --include="$file" "$source_dir/inst.patch"
rustc --edition=2021 --test -Ccodegen-units=8 "$file" -o review
./review --test-threads 3
