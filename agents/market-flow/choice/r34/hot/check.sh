set -eu
cd "$(dirname "$0")"
d=$(mktemp -d "${TMPDIR:?}/hot-XXXXXXXX")
trap 'rm -rf -- "$d"' EXIT
f=packages/engine/src/runtime/group/personal_rescue.rs
(cd "$d"; git apply --include="$f" -) < hot.patch
sed 's/pub(super) //g' "$d/$f" > "$d/personal.rs"
cat tests.rs >> "$d/personal.rs"
rustc --edition=2021 --test -Ccodegen-units=8 "$d/personal.rs" -o "$d/test"
"$d/test" --test-threads=4
