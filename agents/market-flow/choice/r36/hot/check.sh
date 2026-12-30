# 从研究补丁装配实际决策函数，不复刻另一套实现。
set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/hot36-XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
f=packages/engine/src/runtime/group/personal_rescue.rs
for patch in ../../r34/hot/hot.patch hot.patch; do
    (cd "$d"; git apply --include="$f" -) < "$patch"
done
sed 's/pub(super) /pub /g' "$d/$f" > "$d/review.rs"
cat tests.rs >> "$d/review.rs"
rustc --edition=2021 --test -Ccodegen-units=4 "$d/review.rs" -o "$d/test"
"$d/test" --test-threads=3
