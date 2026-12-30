#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
folder=$(mktemp -d "${TMPDIR:?}/check-XXXXXXXX")
trap 'rm -rf -- "$folder"' EXIT
source_file=packages/engine/src/runtime/group/old_retail.rs
(cd "$folder" && GIT_CEILING_DIRECTORIES="$TMPDIR" git apply --include="$source_file" -) <retail.patch
cat "$folder/$source_file" tests.rs >"$folder/all.rs"
/usr/bin/python3 -B -m unittest -v &
py=$!
RUSTC_BOOTSTRAP=1 rustc -Zthreads=4 --edition=2021 -Ccodegen-units=4 --test "$folder/all.rs" -o "$folder/test"
"$folder/test" --test-threads 4
wait "$py"
