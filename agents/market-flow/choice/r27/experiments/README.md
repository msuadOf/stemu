# R27 低吸预算复验

## 边界

[预算补丁](budget.patch)应用在 R25、R26 研究代码之后，或在独立的[可见价对照补丁](visible.patch)之后。后者从本地 5ce91ca1f 提取，在同一程序中允许用 R27_RISK=original 回到 main 的原始观察价。两种行为都在 40 日长局与历史轨迹逐笔对齐。两个程序的基础引擎分别沿用 af6a631c1 和 0ae9a8354 相同的 packages/engine 树。

- 仅连续 Real 局使用。探针在 GameSession 创建后、第一拍前读取每户本股实际持股，安装进当前进程的只读表。每进程一局，同进程重复安装、缺户、缺股或未知模式会报错。这个注册表只用于对照，不能带入正式多局或存档恢复。复验不需要改动历史工作树。
- 仅在 emit_institution_intraday_t0_ops 的低吸买腿用开局基数替换当前 shares。股数为基数乘 (0.002 + 0.008 × intensity) 后取整，保留原浮点截断、至少一手、最多 40,000 股、现金预算与整手约束。信号强度、买入保护、价格、卖腿和窄幅买腿不变。退出学习在该步之后执行，允许整笔等待。开局为零而后来建仓，旧一手下限仍可能产生一手订单，本次未出现零开局机构股对。已清仓时原有持股门槛仍生效。
- J27 为开局表，依次记录账户、股票下标和股数。九列 Z 为标记、全局拍、股票下标、账户、开局股数、当时股数、强度、最多可负担股数和未限量的基础量。原有六列 Z 和 Z,S 另有含义。Y、O、L 沿用 R26。每组全部开局记录都由第一日收盘持股减买入加卖出验证。
- sizing.csv 中 shadow 和 budget 是同一候选路径、当拍同样资金和强度下，分别用当时股数、开局股数算出的整手可报量。adjusted 再计 R26 学习，accepted、filled 是受理与实成。long 只计高价 2001 的 000812 第 26–39 日低吸，未到达该分支的账户不产生行。窄幅买入另由长局计入做 T 总量。版本间比较必须看独立回放，不能把 shadow 当成基线实际申报。
- 每批日志检查 R20 逐笔与交割、R22 风险、R26 尾部。R26 工具内部的 both、learn 分别代表该对照中的原基数、开局基数。R27 输出另用 group 和 anchor 明示。touches.csv、changes.csv 沿用旧字段。next_pct 和 max_pct 分别为按新增批次 FIFO 和最宽当天可归属量计算的次日退出百分比。total_bp 含次日仍未卖出的按收盘估值部分。

## 命令

在本研究分支的两个新工作树中分别构建。已有缓存只读。下例假定启动目录为第一棵干净工作树，第二棵通过 DIRECT 指向同一提交的另一干净工作树。所有命令用 Bash。可复用独立复制的 Cargo 依赖缓存。engine 实际使用 16 个编译线程、64 个代码生成单元。

```bash
set -eu
cache=/data2/home/baiyifan/.cache/stock_market_game
export R=$(mktemp -d "$cache/recheck-r27.XXXXXXXX")
export A="$cache/astra-r25" Q="$cache/astra-r26"
export H="$PWD/agents/market-flow/choice/r27" TMPDIR="$R/tmp"
mkdir "$TMPDIR" "$R/base" "$R/learn" "$R/control" "$R/long"
for k in both learn; do ln -s "$Q/long/$k" "$R/long/$k"; done
for k in main visible; do ln -s "$Q/bug/long/$k" "$R/long/$k"; done
for a in 17 317; do
    ln -s "$A/both/arm-$a" "$R/base/arm-$((a-1))"
    ln -s "$Q/learn/arm-$a" "$R/learn/arm-$((a-1))"
done
export CARGO_TARGET_DIR="$R/target" RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Zthreads=8 -Ccodegen-units=32"
export RUSTC_WRAPPER="$H/../r25/experiments/compiler.sh" CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0 TS_RS_LARGE_INT=number TS_RS_EXPORT_DIR="$TMPDIR/bindings"
build_probe() {
    timeout -k1 294 cargo build --offline --locked --profile smoke -j16 -p engine --lib --features simulation-diagnostics
    (cd agents/market-flow/choice/r20/probe && timeout -k1 180 bash link.sh "$CARGO_TARGET_DIR/smoke" "$1" --cfg r20_fixed)
}
(cd "${DIRECT:?需要第二棵干净工作树}"
 export CARGO_TARGET_DIR="$R/direct-target"
 git apply "$H/experiments/visible.patch"
 git apply "$H/experiments/budget.patch"
 build_probe "$R/control/probe"
 git apply -R "$H/experiments/budget.patch"
 git apply -R "$H/experiments/visible.patch")
patches=("$H/../r24/experiments/sell.patch" "$H/../r25/experiments/decay.patch" "$H/../r26/experiments/learn.patch" "$H/experiments/budget.patch")
for p in "${patches[@]}"; do git apply "$p"; done
build_probe "$R/base/probe"
CARGO_TARGET_DIR="$R/test-target" timeout -k1 294 cargo test --offline --locked -p engine --lib --features simulation-diagnostics --no-run -j16 > "$R/base/unit.log" 2>&1
bin=$(grep 'Executable unittests src/lib.rs' "$R/base/unit.log" | tail -1 | cut -d '(' -f2 | cut -d ')' -f1)
(cd packages/engine && timeout -k1 9 "$bin" --test-threads 12 dip_size:: experience::exit_learning:: runtime::group::adverse_memory:: runtime::group::first_sell:: runtime::group::intraday_review_tests:: runtime::group::execution_cost:: runtime::group::plan_receipt_tests:: runtime::group::roster_offset_tests:: experience::feedback::lifecycle::institutional_transition_tests:: session::institutional_behavior::)
for i in 3 2 1 0; do git apply -R "${patches[i]}"; done
git diff --exit-code -- packages/engine agents/market-flow/choice/r20
cd "$H"
for v in base learn; do
    d="$R/$v"
    old="$A/both"
    if [[ $v == learn ]]; then old="$Q/learn"; fi
    flock "$R/lock" timeout -k1 294 bash experiments/run.sh "$v"
    flock "$R/lock" timeout -k1 294 python3 -B ../r20/metrics/metrics.py "$d"
    flock "$R/lock" timeout -k1 294 python3 -B ../r22/risk/risk.py "$d"
    flock "$R/lock" timeout -k1 294 python3 -B ../r26/tail/tail.py matrix "$d" "$d/tail"
    flock "$R/lock" timeout -k1 294 python3 -B sizing.py "$R" "$v"
    timeout -k1 9 python3 -B tables.py "$d" "$v" "$old"
done
```

后续沿用同一 R 生成[长局](../long/REPLAY.md)、[正常行情](../normal/REPLAY.md)和[图廊](../charts/README.md)。base、learn 的 25 日主矩阵均为 54 个并行进程，分别另起 3、7 个独立进程。校验包括两份原价重放、四份 40 日重放和两份 40 日前 25 日对齐。日线、分钟和计划对照字节，受理、成交、交割对照行序，重报按内容和次数。每项长验收受独立的 294 秒进程树限时与共享锁监督。

### 同拍复算列

sizing.py 同时输出只给开局基数设上限的复算结果。limited 为本人开局和当时持股取小、沿用实际学习系数及两次抽样后的拟买量。changed 是 limited 小于 adjusted 的次数。affected_fills 为这些委托的实成总股数。over 对每笔取实成股数减 limited 的正差后再加总。影子计算不会传回引擎。主矩阵的两组共 108 局均核对原有列严格不变。
