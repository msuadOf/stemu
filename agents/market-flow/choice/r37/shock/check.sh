set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/shock37-XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
src=packages/engine/src/strategy/zi_noise/r37_shock.rs
(cd "$d" && GIT_CEILING_DIRECTORIES="$TMPDIR" git apply --include="$src" -) < shock.patch
cat "$d/$src" tests.rs > "$d/all.rs"
rustc --edition=2021 --test -Ccodegen-units=4 "$d/all.rs" -o "$d/test"
R37_SHOCK=1 "$d/test" --test-threads=4
