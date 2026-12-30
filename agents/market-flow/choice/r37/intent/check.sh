# 外层统一使用 timeout -k1 9。
set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/intent37-XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
src=packages/engine/src/runtime/group/r37_intent.rs
(cd "$d" && GIT_CEILING_DIRECTORIES="$TMPDIR" git apply --include="$src" -) < intent.patch
cat "$d/$src" tests.rs > "$d/all.rs"
rustc --edition=2021 --test -Ccodegen-units=4 "$d/all.rs" -o "$d/all"
R37_INTENT=1 "$d/all" --test-threads=4
