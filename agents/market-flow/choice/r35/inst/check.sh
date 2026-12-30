# 依次装配两轮补丁，保证短测与市场探针使用同一份判断。
set -euo pipefail
cd "$(dirname "$0")"
temp=$(mktemp -d "${TMPDIR:?}/target-XXXXXXXX")
trap 'rm -rf -- "$temp"' EXIT
src=packages/engine/src/runtime/group/r34_sale.rs
(cd "$temp"; git apply --include="$src" -) < ../../r34/inst/inst.patch
(cd "$temp"; git apply --include="$src" -) < inst.patch
cat "$temp/$src" tests.rs > "$temp/test.rs"
rustc --edition=2021 -Ccodegen-units=4 --test "$temp/test.rs" -o "$temp/test"
R35_INST=0 "$temp/test" --test-threads=4 &
off=$!
R35_INST=1 "$temp/test" --test-threads=4
wait "$off"
