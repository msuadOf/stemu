# 按补丁中的原始函数测试，外部施加 9 秒进程树期限。
set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/hot35-XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
src=packages/engine/src/strategy/hot/r35_offset.rs
(cd "$d"; git apply --include="$src" -) < hot.patch
cat "$d/$src" tests.rs > "$d/test.rs"
sed -i 's/pub(super) fn price/pub fn price/' "$d/test.rs"
rustc --edition=2021 --test -Ccodegen-units=4 "$d/test.rs" -o "$d/check"
"$d/check" --test-threads=4
