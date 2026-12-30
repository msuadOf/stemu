# 装配实际研究用的同日记忆，在短测中不需要构建整个探针。
set -euo pipefail
cd "$(dirname "$0")"
temp=$(mktemp -d "${TMPDIR:?}/resume-XXXXXXXX")
trap 'rm -rf -- "$temp"' EXIT
git init -q "$temp"
src=packages/engine/src/runtime/group/r34_sale.rs
for patch in ../../r34/inst/inst.patch ../../r35/inst/inst.patch inst.patch; do
    (cd "$temp"; git apply --include="$src" -) < "$patch"
done
cat "$temp/$src" tests.rs > "$temp/test.rs"
rustc --edition=2021 -Ccodegen-units=4 --test "$temp/test.rs" -o "$temp/test"
"$temp/test" --test-threads=4
