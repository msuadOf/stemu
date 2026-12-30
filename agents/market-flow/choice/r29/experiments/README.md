# R29 双树重放

所有命令按顺序在同一 Bash 中运行。先切到 R29 研究分支根目录。使用新缓存，保留原始实验。需要同级的 astra-r26/bug/arm-{16,316} 和 astra-r28/b/arm-317 作为主线与压力样本的历史对照。缺失时须先按 [R26](../../r26/) 和 [R28](../../r28/) 重建。主线为 0ae9a8354，研究分支与它的 packages/engine 一致。保持 Real，ETF 和平准基金关闭。200 元为 600610 的初始价格。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r29-repeat
export H="$PWD/agents/market-flow/choice/r29" TMPDIR="$R/tmp"
mkdir "$R"
mkdir "$TMPDIR" "$R"/{base,stress,trial} "$R"/{base,stress}/detail
git worktree add --detach "$R/base-src" HEAD
git worktree add --detach "$R/stress-src" HEAD
```

按以下顺序在临时工作树修改工作副本。只有 base 树包含可切换的实验处理，stress 保留 R28 B 行为。

```bash
prepare_trace() (
    set -eu
    cd "$R/$1-src"
    if [[ $1 == stress ]]; then
        for p in r24/experiments/sell r25/experiments/decay r26/experiments/learn r27/experiments/budget r28/experiments/risk; do
            git apply "$H/../$p.patch"
        done
    fi
    git apply "$H/retail/retail.patch"
    git apply "$H/plans/plan.patch"
    /usr/bin/python3 -B "$H/experiments/instrument.py"
    if [[ $1 == base ]]; then git apply "$H/experiments/ask.patch"; fi
)
prepare_detail() (
    set -eu
    cd "$R/$1-src"
    git apply "$H/plans/detail.patch"
    git apply "$H/retail/detail.patch"
    /usr/bin/python3 -B "$H/experiments/detail.py"
)
```

两份构建使用独立 target。第二次构建仅给 engine 加上 opt-level=0。本次在共享主机上初次明细构建触及 294 秒限时，降低编译优化后通过。明细与首轮逐笔交割及判断必须一致。

```bash
export RUSTC_BOOTSTRAP=1 RUSTFLAGS='-Zthreads=8 -Ccodegen-units=32'
export CARGO_INCREMENTAL=0 TS_RS_LARGE_INT=number CARGO_PROFILE_TEST_DEBUG=0
sed 's/-Ccodegen-units=64$/-Ccodegen-units=64 -Copt-level=0/' "$H/../r25/experiments/compiler.sh" > "$TMPDIR/fastwrap"
chmod +x "$TMPDIR/fastwrap"
build_probe() (
    set -eu
    cd "$R/$1-src"
    export CARGO_TARGET_DIR="$R/$1-target" RUSTC_WRAPPER="$H/../r25/experiments/compiler.sh"
    if [[ $2 == /detail ]]; then export RUSTC_WRAPPER="$TMPDIR/fastwrap"; fi
    echo "构建 $1$2，cargo 16 路，engine 16 线程"
    timeout -k1 294 cargo build -p engine --locked --offline -j16 --lib --profile smoke --features simulation-diagnostics
    cd agents/market-flow/choice/r20/probe
    timeout -k1 180 bash link.sh "$CARGO_TARGET_DIR/smoke" "$R/$1$2/probe" --cfg r20_fixed
)
for v in base stress; do prepare_trace "$v"; build_probe "$v" ""; done
flock "$R/lock" timeout -k1 294 bash "$H/experiments/trace.sh" stress
flock "$R/lock" timeout -k1 294 bash "$H/experiments/trace.sh" base trial
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/upstream.py" "$R" stress base trial
bash "$H/experiments/matrix.sh"
for v in base stress; do prepare_detail "$v"; build_probe "$v" /detail; done
flock "$R/lock" timeout -k1 294 bash "$H/experiments/detail.sh"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/pressure.py" "$R"
```

在复跑目录将 trial/trace/2001 与 trial/arm-317/2001 用 upstream.check_replay 对照。其余复验按[方向计划](../plans/README.md)、[大散户](../retail/REPLAY.md)、[双价统计](../metrics/REPLAY.md)、[图廊](../charts/README.md)操作，将各页示例中的 R 换成新的缓存路径。原始数据不写入仓库。矩阵使用同一批 27 个种子，复用 54 局历史主线，新增 54 局候选。三组各开关诊断一次，另有两组明细重放，共新增 62 局。

## 诊断字段

- U29 只记录到期的机构和是否观察。T29 为实际观察者对每只股票的做 T 决策，含本拍首个退出原因、风格、价格与正数候选股数。未观察者不沿用旧信号。flags 低位至高位为计划暂停、紧急卖出、风险压力、有效逆向暂停、本人在途、原始逆向暂停。早退路径尚未求值的位为 0，不能据此认定风险低。
- H29 记录在手、合计和挂卖股数。F29 分拆个人成本与账户风险。P29、Q29 对应方向计划。A29 只在单边卖一实际改变偏离信号时记录。各字段由当时可见信息求得，无额外随机抽样。
- upstream.py 从原始订单和实成复核每分钟归属。trace/windows.csv 给出三种窗口，trace/causes.csv 给出每个上游分钟各原因户数。汇总见 [results](../results/)。pressure.py 验证 H29、F29 的分解和两次重放的一致性。
