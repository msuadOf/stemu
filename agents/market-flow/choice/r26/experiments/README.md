# 退出能力学习实验复验

[补丁](learn.patch)仅适用于独立工作树中的 R25 组合，沿用 R24 精细等待、R25 买价重评，不含 R26 首笔前可见价修复。运行环境为 Real 连续局，ETF 和平准基金关闭。交易制度、撮合、T+1 可卖股数、资金冻结、费用、方向计划和真实卖出路径都沿用既有实现。新增状态跳过序列化，正式接入前还需要存档迁移、哈希与恢复一致性测试。没有新增运行时依赖。

## 决策与成交如何对应

1. 只在本人同股本次持仓周期内，收到真实买入后登记当天股数和含费成本。做 T 与方向买入共同占用资金。以后每笔卖出按实际净额分配，先冲销更早的新增隔夜批次，最后归入初始底仓。当天新买不参与冲销，清仓结束记忆。FIFO 是研究归属，并非交易所替交易者指定卖出哪批。
2. 对每个年龄为 1 至 5 个交易日的批次，C 为含费买入成本，R 为已回收净额，限制在零与实售股数对应的成本之间。及时回款 F 把各次正净额分别除以卖出时的批次年龄后相加，最多计 R。支持量为各批次 2C + F 之和，压力为各批次 (C − R) × 当前年龄之和。无压力时保留原委托，否则保留比例为支持量除以两者之和，向下取整到万分位。超过五日的未售批次仍先冲销，已不贡献压力。窗口、系数 2 和衰减方式均为待检验假设。比例不随全部批次金额等比例放大而变，也不会在顺利回款时主动超过原策略规模。
3. 只在做 T 低吸和窄幅报价买腿原本允许买入时，独立确定性子流按比例的平方根抽取出手意愿，保留时按相同比例缩量，尾数随机取整到手。可整笔等待，不保底。没有按代码、目标涨跌幅或全市场盘口决定买量。卖腿、原委托价格和风险暂停不改，释放的预算可用于其他股票。
4. Y 记录依次为标记、全局拍、股票下标、账户、分支、原拟买量、保留比例、意愿抽样、整手抽样、调整后拟买量。数量为股。O 为受理与成交，L 为交割。三者分开核对。无卖出窗口可由最近五天的含费支出独立还原比例。其他窗口逐个复算比例到申报量的映射，另用交割独立复核 FIFO 退出，未逐笔独立重建所有有卖出窗口的及时回款。

## 复跑

在研究分支的干净工作树根目录用 Bash 执行，R25 和本次风控缓存只读。每段长验收有独立外层监督，同一时间只有一批。编译按本机已有依赖缓存设置 16 路，engine 另用 16 线程和 64 个生成单元。首次并行构建受主机争用影响超时，改为错开编译，未放宽限时。

```bash
set -eu
cache=/data2/home/baiyifan/.cache/stock_market_game
export R=$(mktemp -d "$cache/recheck-r26.XXXXXXXX")
export H="$PWD/agents/market-flow/choice/r26" A="$cache/astra-r25"
export D="$R/learn" TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir "$TMPDIR" "$D" "$R/long"
ln -s "$A/both/arm-17" "$D/arm-16"
ln -s "$A/both/arm-317" "$D/arm-316"
ln -s "$A/long/both" "$R/long/both"
export RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Zthreads=8 -Ccodegen-units=32" CARGO_INCREMENTAL=0
export RUSTC_WRAPPER="$H/../r25/experiments/compiler.sh"
export CARGO_PROFILE_TEST_DEBUG=0 TS_RS_LARGE_INT=number TS_RS_EXPORT_DIR="$TMPDIR/bindings"
git apply "$H/../r24/experiments/sell.patch"
git apply "$H/../r25/experiments/decay.patch"
git apply "$H/experiments/learn.patch"
timeout -k1 294 cargo build --offline --locked --profile smoke -p engine --lib -j16 --features simulation-diagnostics
(cd "$H/../r20/probe" && timeout -k1 180 bash link.sh "$CARGO_TARGET_DIR/smoke" "$D/probe" --cfg r20_fixed)
CARGO_TARGET_DIR="$R/test-target" timeout -k1 294 cargo test --offline --locked -j16 -p engine --lib --features simulation-diagnostics --no-run >"$D/unit.log" 2>&1
bin=$(grep 'Executable unittests src/lib.rs' "$D/unit.log" | tail -1 | cut -d '(' -f2 | cut -d ')' -f1)
(cd packages/engine && timeout -k1 9 "$bin" --test-threads 12 experience::exit_learning:: runtime::group::adverse_memory:: runtime::group::first_sell:: runtime::group::intraday_review_tests:: runtime::group::execution_cost:: runtime::group::plan_receipt_tests:: runtime::group::roster_offset_tests:: experience::feedback::lifecycle::institutional_transition_tests:: session::institutional_behavior::)
git apply -R "$H/experiments/learn.patch"
git apply -R "$H/../r25/experiments/decay.patch"
git apply -R "$H/../r24/experiments/sell.patch"
git diff --exit-code -- packages/engine
flock "$R/lock" timeout -k1 294 bash "$H/experiments/run.sh"
flock "$R/lock" timeout -k1 294 python3 -B "$H/../r20/metrics/metrics.py" "$D"
flock "$R/lock" timeout -k1 294 python3 -B "$H/../r22/risk/risk.py" "$D"
cd "$H"
timeout -k1 9 python3 -B -m unittest test_response test_matrix test_concentration
flock "$R/lock" timeout -k1 294 python3 -B response.py "$R"
timeout -k1 9 python3 -B matrix.py "$R" "$A/both"
flock "$R/lock" timeout -k1 294 python3 -B tail/tail.py long "$R/long" "$R/tail-long"
flock "$R/lock" timeout -k1 294 python3 -B tail/tail.py matrix "$D" "$R/tail"
timeout -k1 9 python3 -B concentration.py "$R"
ln -s "$cache/astra-r26/bug" "$R/bug"
```

[图廊步骤](../charts/README.md)复用以上 R，保留 Web 的 NODE_PATH。首次执行的两份对照重放和新 40 日前缀由 response.py 检查。日线、分钟、计划按字节，O、L 按行序，X 按内容和次数。matrix.py 还检查 R25 复用的对照逐种子逐股均与其归档一致。新目录下的 matrix、response、tail 和 tail-long 可与仓库结果表逐一比较。
