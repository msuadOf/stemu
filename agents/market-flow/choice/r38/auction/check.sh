set -euo pipefail
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/auction38-XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
file=packages/engine/src/strategy/zi_noise/r38_auction.rs
(cd "$d" && GIT_CEILING_DIRECTORIES="$TMPDIR" git apply --include="$file" -) < auction.patch
cat "$d/$file" tests.rs > "$d/unit.rs"
rustc --edition=2021 -Ccodegen-units=4 --test "$d/unit.rs" -o "$d/tests"
R38_AUCTION=1 "$d/tests" --test-threads=4
