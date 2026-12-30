set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/guard38-XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
src=packages/engine/src/runtime/group/r38_guard.rs
(cd "$d" && GIT_CEILING_DIRECTORIES="$TMPDIR" git apply --include="$src" -) < guard.patch
cat "$d/$src" tests.rs > "$d/all.rs"
rustc --edition=2021 --test -Ccodegen-units=4 "$d/all.rs" -o "$d/test"
R38_GUARD=1 "$d/test" --test-threads=5
