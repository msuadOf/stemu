# 在缓存目录独立编译真实门槛函数，避免重复编译整个 engine。
set -euo pipefail
cd "$(dirname "$0")"
source_dir="$PWD"
mkdir -p "$R/tmp/exit"
run=$(mktemp -d "$R/tmp/exit/check-XXXXXXXX")
cd "$run"
file=packages/engine/src/runtime/group/exit_noval.rs
git apply --include="$file" "$source_dir/exit.patch"
rustc --edition=2021 --test -Ccodegen-units=8 "$file" -o gate
./gate --test-threads 3
