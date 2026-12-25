#!/usr/bin/env bash
# 运行全部形式化验证：Z3 SMT 模型 + Kani 源码级证明。任一失败即非零退出。
# 用法：scripts/formal-verify.sh [--skip-kani]
set -euo pipefail
cd "$(dirname "$0")/.."

fail=0
for model in packages/engine/formal/*.smt2; do
  out="$(z3 "$model")"
  # 每个反例查询都必须是 unsat；出现 sat / unknown / error 即失败
  if echo "$out" | grep -qv '^unsat$'; then
    echo "FAIL: $model" >&2
    echo "$out" >&2
    fail=1
  else
    echo "OK:   $model ($(echo "$out" | wc -l) 个反例查询均 unsat)"
  fi
done

if [[ "${1:-}" != "--skip-kani" ]]; then
  # `cargo kani` 对 engine 内所有 #[kani::proof] 逐个验证
  cargo kani -p engine || fail=1
fi
exit "$fail"
