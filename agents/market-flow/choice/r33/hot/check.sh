# 从实验补丁取纯判断函数，用基线不退出作红灯。
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d "${TMPDIR:?需要研究目录}/review-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
if [[ "$1" == base ]]; then
  cat >"$tmp/run.rs" <<'RS'
fn stop(_:u64,_:usize,_:i64,_:Option<i64>)->Option<&'static str>{None}
fn blocked(_:bool,_:bool,_:bool,_:bool)->bool{false}
RS
elif [[ "$1" == ext_exit ]]; then
  (cd "$tmp"; git apply --include=packages/engine/src/runtime/group/round/rescue.rs -) <hot.patch
  sed "s/pub(super) fn/fn/g" "$tmp/packages/engine/src/runtime/group/round/rescue.rs" > "$tmp/run.rs"
else
  exit 1
fi
cat tests.rs >> "$tmp/run.rs"
rustc --edition=2021 -Ccodegen-units=8 --test "$tmp/run.rs" -o "$tmp/test"
"$tmp/test" --test-threads 4
