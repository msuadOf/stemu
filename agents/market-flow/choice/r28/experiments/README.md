# R28 低吸上限与独立库存预算复验

## 单变量

在独立工作树应用 R24、R25、R26、R27 四份研究补丁后再应用 [risk.patch](risk.patch)。仅用于 Real、每进程一局、连续执行的五股实验。R24_SELL、R25_MEMORY、R26_EXIT、R27_SIZE 必须固定为 pace、revalue、learn、opening，见 [run.sh](run.sh)。关闭 ETF、平准基金与公司系统，不改企业经营、Simple、撮合、卖出资格、费率、限价、交易制度或方向计划。每个种子各版本独立演化。脚本内部左组为 16 和 316，右组为 17 和 317。R26 旧工具的 both 和 learn 只表示本组左右两侧。

- opening 是原 R27。低吸买腿以本人本股实际开局股数乘原强度系数。A 仅将基数换为开局股数与 R26 同字段 acct.shares 的较小值。后者包含当日买入尚不可卖的股数，扣除挂卖余量。原一手下限、40,000 股上限、资金、整手及退出学习均保留。窄幅买腿不改基数。开局为零后建仓时 A 仍可能因原一手下限报一手。
- B 在 A 之后对低吸和窄幅两条做 T 买腿同时应用一份本人本股的股数预算。上限取开局股数乘该户原有 adverse_move_threshold_bp 再除以 1,000 向下取整。用同一参考价计，假设额外库存遭受 1,000 bp 压力损失时，愿损失不超过开局名义本金的个人阈值。这是实验假设，个人阈值原用途为逆向波动的容忍程度。未用真实 A 股损益校准，也不代表交易所涨跌幅。开局零股对应额度零。
- 做 T 买单申报预占，按 Filled 逐笔将已成交部分转为未回收股数，Terminated 解除余量，包含同拍拒单、撤单和日终到期。做 T 卖出实成冲减未回收数，先卖不攒未来信用。方向买入不占用，方向卖出后未回收数最多为剩余真实总持股。额度扣掉未回收和预占，按剩余整手截断退出学习后的拟买量。只影响买量，不强迫减仓或重报。以股为单位的策略净敞口与按交易日分批的 FIFO 统计分开。买后卖可来自原底仓，交易系统仍执行 T+1。
- 研究探针在每拍 session.step 成功后按委托原始动机逐事件更新，下一拍才可读取。每进程只安装一次开局持仓。全局表和探针回写缺少多局隔离、存档恢复和事务回滚，不能作为正式实现。启用 B 依赖原有学习入口和完整日志。不得把补丁直接作为默认开关部署。

## 核对

J27、九列 Z、Y 分别记录开局、低吸基础量及原学习折减，见 [R27](../../r27/experiments/README.md)。W28 为全局拍、证券下标、账户、买入分支、阈值、开局股数、真实总持股、未回收、在途买量、学习后股数和允许股数。K28 为日、日内拍、证券下标、账户、事件 N/F/C、动机 T/P、方向 B/S、股数、订单号。N 代表 Submitted，可含同拍被拒的申报。F 代表 Filled，C 代表 Terminated 的剩余股数。另以 O 中的 Execution 买卖两腿交叉核对，不重复记账。

[inventory.py](../inventory.py) 复算两档 108 局与两条 40 日路径，独立验证开局、逐笔、每次股数学习、每次限额和每日预占清零。inventory.csv 中 dip 为进入低吸计算的次数，reverse 和 excess 是同路径若恢复固定开局将超过在手口径的次数与股数。vs_total 和 total_extra 是同拍若含挂卖余量会多报的次数和股数。均在原资金和整手约束之后、退出学习之前计算，不能当作另一版本的成交。want、allowed、submitted、filled 汇总两条做 T 买腿的学习后意愿、预算后允许、实际申报和实际成交股数。reduced、blocked 为预算削减、削至零的次数，pending 为 B 读到在途买量大于零的次数，resumed 为同户同股被阻断后首次再申报的次数。512 行只取高价 2001 的 000812 第 26–39 日。

## 复跑

从全新研究工作树根目录执行。历史数据依赖同一缓存根目录下的 astra-r26 和 astra-r27，缺失时按其各自实验说明重建。先在独立目录编译和链接，全程不写历史树。依赖均来自现有工具链。

```bash
set -eu
cache=/data2/home/baiyifan/.cache/stock_market_game
export R=$(mktemp -d "$cache/recheck-r28.XXXXXXXX")
export H="$PWD/agents/market-flow/choice/r28" TMPDIR="$R/tmp"
mkdir "$TMPDIR" "$R/a" "$R/b" "$R/long"
ln -s "$cache/astra-r26/long/learn" "$R/long/current"
ln -s "$cache/astra-r27/long/learnNew" "$R/long/opening"
for arm in 17 317; do
    ln -s "$cache/astra-r27/learn/arm-$arm" "$R/a/arm-$((arm-1))"
    ln -s "$R/a/arm-$arm" "$R/b/arm-$((arm-1))"
done
patches=("$H/../r24/experiments/sell.patch" "$H/../r25/experiments/decay.patch" "$H/../r26/experiments/learn.patch" "$H/../r27/experiments/budget.patch" "$H/experiments/risk.patch")
for p in "${patches[@]}"; do git apply "$p"; done
export CARGO_TARGET_DIR="$R/target" RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Zthreads=8 -Ccodegen-units=32"
export RUSTC_WRAPPER="$H/../r25/experiments/compiler.sh" CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0 TS_RS_LARGE_INT=number TS_RS_EXPORT_DIR="$TMPDIR/bindings"
timeout -k1 294 cargo build --offline --locked --profile smoke -j16 -p engine --lib --features simulation-diagnostics
(cd "$H/../r20/probe" && timeout -k1 180 bash link.sh "$CARGO_TARGET_DIR/smoke" "$R/a/probe" --cfg r20_fixed)
CARGO_TARGET_DIR="$R/test-target" timeout -k1 294 cargo test --offline --locked -p engine --lib --features simulation-diagnostics --no-run -j16 > "$R/a/unit.log" 2>&1
bin=$(grep 'Executable unittests src/lib.rs' "$R/a/unit.log" | tail -1 | cut -d '(' -f2 | cut -d ')' -f1)
(cd packages/engine && timeout -k1 9 "$bin" --test-threads 12 dip_size:: experience::exit_learning:: runtime::group::adverse_memory:: runtime::group::first_sell:: runtime::group::intraday_review_tests:: runtime::group::execution_cost:: runtime::group::plan_receipt_tests:: runtime::group::roster_offset_tests:: experience::feedback::lifecycle::institutional_transition_tests:: session::institutional_behavior::)
for i in 4 3 2 1 0; do git apply -R "${patches[i]}"; done
git diff --exit-code -- packages/engine agents/market-flow/choice/r20
cd "$H"
timeout -k1 9 bash -ec 'python3 -B -m unittest test_inventory & a=$!; ruff check --no-cache *.py & b=$!; wait "$a"; wait "$b"'
bash experiments/matrix.sh
flock "$R/lock" timeout -k1 294 python3 -B inventory.py "$R"
```

各长验收共享同一个锁。A 并行 57 局，B 并行 55 局，指标复算并行 24 路。旧版本重放核验高价 2001 的 40 日、原价 2001 的 25 日。两条新高价长局前 25 日与矩阵核对。日线、分钟、计划对照字节，申报、成交、交割对照顺序，重报核对内容与次数。后续依次执行 [联合判定](../gates/REPLAY.md)、[40 日核对](../long/REPLAY.md) 和 [离线图廊](../charts/README.md)。
