# 在独立探针树先装配四个共用版本。第二次用 sole 将独立候选叠加到同一棵树。
set -euo pipefail
cd "$R/probe"
test "$(git rev-parse HEAD)" = "$(git rev-parse c49cddcd5)"
case "${1:?需要 base 或 sole}" in
    base)
        test -z "$(git status --porcelain)"
        cp "$H/lab/scale.rs" packages/engine/src/strategy/fundamental/r31_scale.rs
        for patch in lab/fixture ../r29/plans/plan ../r30/trend/trend ../r30/value/value retail/retail hot/hot; do
            git apply "$H/$patch.patch"
        done
        /usr/bin/python3 -B "$H/lab/attach_trace.py"
        git apply "$H/inst/inst.patch"
        ;;
    sole)
        test -f packages/engine/src/strategy/fundamental/r31_scale.rs
        git diff -U1 0ae9a8354..2c733af10 -- packages/engine | git apply
        ;;
    *) echo "未知装配模式" >&2; exit 1;;
esac
