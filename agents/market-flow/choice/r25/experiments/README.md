# R25 做 T 买入参考重评复验

[研究补丁](decay.patch)叠加在 [R24 卖出实验补丁](../../r24/experiments/sell.patch)上，后者已经含 R22 统一执行记忆。只在 2440a9655 对应的引擎树上做连续 Real 局。两个补丁都没有进入运行时源码。

## 交易假设

只在已进入机构底仓做 T 风险复核、本人存在真实买入订单且原始逆向选择判断为真时才重评。每次买入按现有模型在同拍内按同户、同股、同订单合并，以整分均价和真实买入发生的市场分钟更新。即使同一委托分多拍成交，最后一笔也会刷新时钟。部分卖出不更新，清仓或持仓核销随 HoldingEpoch 消失。初始分配、委托受理、撤单和未成交都不会刷新。

- 设买价为 B，观察价为 P，昨收为 C，个人原有逆向选择阈值为 h bp。年龄 a 为观察与最后买入之间的已完成市场分钟差。前 240 个市场分钟按 B 判断。之后旧价向 min(B, C) 线性移动，换权比例为 min(1, max(0, a − 240) × h / 960000)。参考价按有理数比较，全程不对分取整。P 低于新参考价的幅度达到 h 即继续暂停。
- 960000 来自 4 × 240 × 1000。耐受 1000 bp 的人再用 4 个交易日换完，300 bp 的人再用约 13.3 个交易日。240 分钟保护期、4 日和线性换权是待检验的游戏假设。权重更新不要求成交。若昨收仍高、今日再次急跌，历史买价即使完全失去独立影响也可继续暂停。昨收高于买价时不会凭空新增风险暂停。
- 方向计划、受挫登记、成本信号、账户风险、紧迫卖出、封单恐惧、T+1 及资金检查全部保留。方向计划因旧买价而暂停时，仍可能间接限制做 T。没有生成订单、增加现金、修改撮合或根据股票代码和种子调整策略。固定种子和股票筛选仅用于额外诊断。
- 仅研究时给 HoldingEpoch 附加一个不参与序列化的分钟事实。不可用于中途保存和加载，正式接入前必须落实存档、状态校验、哈希和恢复测试。在重评实际需要该时间却缺少事实时显式报错。

## 运行方法

从本分支独立的干净工作树根目录使用 Bash。已有 R22、R24 原始缓存只读。需要同一主机现有的 Rust 工具链和 Web 的 Playwright。为多核构建，实际在已有依赖的独立缓存中用 16 路 Cargo，并给 engine 指定 16 个编译线程和 64 个代码生成单元。未复用旧 engine 二进制。

```bash
set -eu
cache=/data2/home/baiyifan/.cache/stock_market_game
export R=$(mktemp -d "$cache/recheck-r25.XXXXXXXX")
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir "$TMPDIR" "$R/decay"
ln -s "$cache/astra-r22/final" "$R/uniform"
ln -s "$cache/astra-r24/pace" "$R/pace"
export H="$PWD/agents/market-flow/choice/r25" PROBE="$R/decay/probe"
export RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Zthreads=8 -Ccodegen-units=32" CARGO_INCREMENTAL=0
git apply "$H/../r24/experiments/sell.patch"
git apply "$H/experiments/decay.patch"
export RUSTC_WRAPPER="$H/experiments/compiler.sh"
flock "$R/lock" timeout -k1 294 cargo build --offline --locked --profile smoke -p engine --lib -j16 --features simulation-diagnostics
(cd "$H/../r20/probe" && flock "$R/lock" timeout -k1 180 bash link.sh "$CARGO_TARGET_DIR/smoke" "$PROBE" --cfg r20_fixed)
export CARGO_PROFILE_TEST_DEBUG=0 TS_RS_LARGE_INT=number TS_RS_EXPORT_DIR="$R/tmp/bindings"
flock "$R/lock" timeout -k1 294 cargo test --locked --offline -j16 -p engine --lib --features simulation-diagnostics --no-run >"$R/test-build.log" 2>&1
bin=$(sed -n 's/.*Executable unittests src\/lib.rs (\(.*\))/\1/p' "$R/test-build.log" | tail -n1)
(cd packages/engine && timeout -k1 9 "$bin" --test-threads 12 runtime::group::adverse_memory:: runtime::group::first_sell:: runtime::group::intraday_review_tests:: runtime::group::execution_cost:: runtime::group::plan_receipt_tests:: runtime::group::roster_offset_tests:: experience::feedback::lifecycle::institutional_transition_tests:: session::institutional_behavior::)
git apply -R "$H/experiments/decay.patch"
git apply -R "$H/../r24/experiments/sell.patch"
for m in decay both; do
    flock "$R/lock" timeout -k1 294 bash "$H/experiments/run.sh" "$m"
    flock "$R/lock" timeout -k1 294 python3 -B "$H/../r20/metrics/metrics.py" "$R/$m"
    flock "$R/lock" timeout -k1 294 python3 -B "$H/../r22/risk/risk.py" "$R/$m"
done
cd "$H"
timeout -k1 9 python3 -B -m unittest test_clock test_matrix
flock "$R/lock" timeout -k1 294 python3 -B clock_audit.py "$R"
timeout -k1 9 python3 -B matrix.py "$R"
```

每个版本的 arm-17、317 是原价、200 元实验，arm-16、316 在候选目录下均引用 R22 统一。每批 54 个进程各跑 25 日，另并发两局高价 40 日和一局原价对照 25 日。原价重放与高价前 25 日比对日线、分钟、计划、受理、成交、交割和重报。长局统一组再与 R24 同一 40 日危机轨迹逐一核对。原始 O、L 保留顺序，X 按内容和出现次数核对。

## 新增诊断

- 种子 2001 的 000812 在原判断为暂停时输出 12 列 M 记录，依次为标记、全局拍、账户、最后买价、买入市场分钟、观察市场分钟、观察价、昨收、个人阈值、重评后是否暂停、是否叠加其他暂停、实际采用的逆向暂停。价格单位为分。R20 已有的 5 列 M 表示同拍双向成交，解析时严格区分。
- [时钟核对](../clock_audit.py)根据原始成交逐单还原价格和时间，按拍前观察独立计算门槛，并对照 R24 暂停掩码和买入分支。clock.csv 的 owner 为 0 表示全体，512 表示单户。raw、released、blocked 分别是原判断命中、按新公式可以解除、实际仍采用逆向暂停的户拍数。fresh 为其中年龄不超过 240 的户拍数。other、buy、no_buy 只在统一旧轨迹有原始分支记录时有解释力，其他组未统计。direct_qty、direct_filled 只计解除当拍受理的做 T 买单及其后续真实成交。
- witness.csv 只列解除当拍有买单的情况。连续竞价首拍无法从上拍末连续盘口取得卖一时留空，其余使用上一拍结束时可见的卖一。pause_at_ask 仅在卖一存在时把它代入相同判断，用于排查尚无成交时的风险。此字段不改变策略，也不代表卖一一定可成交。
- [矩阵](../matrix.py)交叉核对风险与资金表、汇总与种子及旧版本引用。decay_on_pace 是组合相对精细等待，interaction 是组合减两个单因素再加统一组。按种子分别统计增减、相同、缺失和中位差。详细损益和图廊分别见 [真实交割复算](../loss/REPLAY.md)及 [离线图廊](../charts/README.md)。
