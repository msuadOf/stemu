# R22 机构委托研究复验

[候选补丁](memory.patch)针对本地 `0ae9a8354`，已核对该提交的 packages/engine 与 R21 游资修复版 `38ec872d0` 相同。补丁只供 Real 连续运行研究，未修改交易制度、撮合、资产、企业经营或 Simple。遵循 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 约定，从真实成交方向区分主动与被动。

## 决策

- 仅在方向和观点一致的 Active 非 Urgent 计划、连续竞价、本人真实在途子单与计划一致时考虑撤回。以账户和股票索引，核对计划、股票日、方向、数量、原价、委托号。原单实成量由在途票的原量减余量得出。只记最近一次提交，重新提交会重置时钟。没有把不同计划或跨日意向相加。
- 等待时间是本股已完成的交易分钟之差。每个计划日映射为一分钟子单耐心，这是本次研究假设。等待比例以 1 为上限。到期需求为原量乘等待比例向下取整，扣除实际成交量后，按可见对手首档缩小、向下按手取整。不足一手时不主动重报。
- 意愿预算以原价乘个人复核幅度与信心，再按等待比例及未成比例折减。让价成本取偏离原限价与当前买卖价差中的较大者，两者不相加。对手价相对本人曾见最优价恶化超过一档、无双边、限价冲突、涨跌停价或档量不足时不付价差。仅记录本人观察到且满足可见性检查的报价，未假定当时排队一定能成交。
- 撤回意向本身不释放资产。真实在途票释放且身份匹配后，另一次观察再以当时的价格、剩余量、资金和持仓重算。只有 Normal 决策给出对手首档价格且数量合格才进入主动尝试，原有普通卖出拆单还能继续缩小。否则尝试 Patient 重新等待，后续仍取决于协调、路由、风控及撮合。
- 首轮探索在种子 13、首日第 63 拍发现 000812 的 515 账户原单剩余 5,000 股却拟卖 6,000 股。普通卖量二次拆分覆盖了上限。正式版保留两次限制中较小的数量，并统一初始与后续对手价筛选。首轮数据不纳入验收。
- 研究补丁带组内回滚和状态哈希。记忆在同一股票日生效，旧值可留到下次提交覆盖。日终重建、热恢复的等价性未验收，日志直接写入标准错误，不宜原样部署。

## 逐笔验证

[trace_memory.py](../trace_memory.py) 中 X 行为决策意图。C 记录全局拍、股、户、计划、买卖标记、原量、余量、等待分钟、原价、最佳对手价、当前对手价、当时愿付价差股数、旧单号。A 为再次观察后愿付价差的申报，W 为转回 Patient 的申报，均记录全局拍、股、户、计划、买卖标记、申报价和量。A 的需求可能随等待继续增加，但不得突破原余量。W 走普通新子单策略，没有沿用主动数量上限。

同股同户同日同计划同侧的 C 与随后 A 或 W 配对。未配对可能涉及成交、计划变化或收市，不等于撤单失败。O 行按股、户、日、受理拍、方向和计划动机匹配实际受理与成交。另由 [风险工具](../risk/README.md) 核实委托唯一性、主动方向及真实成交量。A 的 active 计有异户主动成交的重报单数，other_qty 包含同拍被动、以后被动和集合成交。W 可能在送达时已可成交，单列 wait_active。sync_chase_ticks 表示同步追价中至少一户来自 A，double_ticks 要求至少两户来自 A。不能据此排除改挂、撤单、报价变化等间接影响。

## 命令

在本分支的独立干净工作树根目录用 Bash 执行。基准和候选分别构建，所有输出进入新缓存。也可像本轮一样直接复用同引擎、同探针的 R21 修复版 17、317 作为本轮 16、316。每批 54 路，逐笔和图廊各 24 路，共用一把验收锁。若与其他任务共享资源，应将 LOCK 指向共用锁文件。

```bash
set -eu
export D=$(mktemp -d /data2/home/baiyifan/.cache/stock_market_game/r22-check.XXXXXXXX)
export TMPDIR="$D/tmp" RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Zthreads=8 -Ccodegen-units=32"
mkdir "$TMPDIR"
LOCK=${LOCK:-$D/lock}
H="$PWD/agents/market-flow/choice/r22"
build_probe() {
  export CARGO_TARGET_DIR="$D/target-$1"
  timeout -k1 294 cargo build -p engine --locked --offline -j16 --lib --profile smoke --features simulation-diagnostics
  (cd "$H/../r20/probe" && bash link.sh "$CARGO_TARGET_DIR/smoke" "$D/$1" "${@:2}")
}
build_probe base
git apply --check "$H/experiments/memory.patch"
git apply "$H/experiments/memory.patch"
build_probe memory --cfg r20_fixed
(
  cd "$H/../r20/probe"
  PROBE="$D/base" flock "$LOCK" timeout -k1 294 bash batch.sh 16 316
  PROBE="$D/memory" flock "$LOCK" timeout -k1 294 bash batch.sh 17 317
)
cd "$H"
timeout -k1 9 python3 -B -m unittest test_trace
flock "$LOCK" timeout -k1 294 python3 -B ../r20/metrics/metrics.py "$D"
flock "$LOCK" timeout -k1 294 python3 -B risk/risk.py "$D"
flock "$LOCK" timeout -k1 294 python3 -B trace_memory.py "$D"
flock "$LOCK" timeout -k1 294 python3 -B charts/charts.py "$D"
```

[图廊验证](../charts/README.md)需要仓库 Web 工程现有的 Playwright 依赖。完整图廊、日志、日线、分时和按拍计划文件只保留在缓存中。
