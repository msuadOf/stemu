# R17　探针与 Real 回归

[probe.rs](probe.rs)在两个独立构建上使用同一份观察逻辑。基线使用本地 79c89d9f9 和 `--cfg r17_base`，新引擎显式选择 Real 或 Simple。为隔离策略差异，两侧均使用[五股分钟夹具](../../../market-emergence/setup.rs)并移除游资，把流通股分类分配改为散户 47%、机构 53%。保留 500 个散户、25 个机构和一个未下单玩家，持仓在角色内部随机分配。企业经营、ETF、平准基金和价格笼子关闭，保留原始 T+1、费率、各股原始涨跌停比例、每股一分价位和买入百股单位。与 R16 的初价和分钟计量方式相同，投资者结构不同。

## 复验命令

在 R17 研究树的本目录运行 Bash，D 使用新的缓存目录。两次 Cargo 各自使用独立 target，每次以 16 路构建，rustc 前端 8 线程。若使用已建库，须确认对应来源、profile、特性和编译参数。每个模拟批次含 24 个进程，运行时输出进程及 CPU 快照。先独立跑两次旧引擎校验可重现性，再运行两个新模式。有 12 个相同种子，每局 5 个交易日，不能用自然日替代交易日。

```bash
set -eu
export D=$(mktemp -d /data2/home/baiyifan/.cache/stock_market_game/check-r17.XXXXXXXX)
export TMPDIR="$D/tmp"
mkdir "$TMPDIR"
git worktree add --detach "$D/old" 79c89d9f9
export RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Zthreads=8 -Ccodegen-units=32"
build_probe_lib() {
    CARGO_TARGET_DIR="$1" timeout -k1 294 cargo build -p engine --manifest-path "$2/Cargo.toml" --lib --locked --offline --features simulation-diagnostics --profile smoke -j16
}
build_probe_lib "$D/base-target" "$D/old"
build_probe_lib "$D/target" "$(git rev-parse --show-toplevel)"
bash link-probe.sh "$D/base-target/smoke" "$D/probe-base" --cfg r17_base
bash link-probe.sh "$D/target/smoke" "$D/probe-modes"
flock "$D/lock" timeout -k1 294 bash batch-probe.sh "$D/probe-base" base base-repeat
flock "$D/lock" timeout -k1 294 bash batch-probe.sh "$D/probe-modes" real simple
timeout -k1 9 bash verify-probe.sh base-repeat real
```

## 文件语义

每组单独目录，文件名为种子加以下后缀。验收按实际字节比较，不忽略时间字段，不过滤或重排存档键值。

- `.csv` 为每日每股一行。价格以分计，数量以股计，成交量与日 K 核对。
- `.minute` 每股每日 255 拍，末笔价格仅在该拍成交时有值，金额为分。买卖一只记连续竞价拍末。同户成交单列，连续期按 [ADR-0042](../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 和 Execution.side 区分主动方向。异主主动买量加异主主动卖量再加同户量须等于总成交量。Simple 如出现同户成交，立即停止并报告。
- `.depth` 与分钟表逐行对应。仅在连续竞价记录真实公开盘口。前五个档位按买价降序、卖价升序给出分价和聚合股数。缺档留空。last_price 取快照中的当拍市场价，bid_inner 和 ask_inner 在完整可见盘口上统计距该价一至五分的买方下档和卖方上档，排除现价档，包含五档展示之外的真实挂单。未按涨跌停剩余空间自行改写分母。
- `.flow` 按 Submitted 计受理张数，按 Terminated 的 Voluntary、RetailReview、Reprice 计实际撤单张数。不含日终清理、拒绝和未执行的撤单意图。每笔受理只计一次，不能推断其一定成交或成为静态挂单。
- `.ledger` 对每个交易日全部账户核对期初和期末现金差等于当日双腿实付费用，且各股合计持仓等于流通股数，现金非负，锁定股数不超持仓。个人确认日志按当日日初回执水位筛选，买卖双腿总量分别与成交量核对。日终核账不能替代盘中 T+1 与冻结单测。
- `.save` 为最后一日结算完成并推进自然日后的完整 SaveSlot JSON，含账户、交易确认和运行时状态。字节对照覆盖本夹具、本时长和列出的可见结果，不代表所有配置的未观测内部状态都已验证。

本轮没有修改交易制度。交易时钟与存档范围沿用 [ADR-0011](../../../../docs/decisions/0011-market-time-observations-and-position-risk.md)、[ADR-0025](../../../../docs/decisions/0025-day-end-only-persistence.md) 和[交易规则](../../../../docs/trading-rules.md)的既有约束。

## 含游资的 Real 旁路

额外检查五股夹具默认的 500 散户、25 机构和 6 游资，流通股分配比例分别为 45%、53%、2%。只对比旧引擎与新 Real，不纳入双角色图廊、成交或五档统计。种子 7、13、42 各运行两个交易日。输出位于独立的 hot-base 与 hot-real 目录。后一条命令完成后自动逐字节检查六种文件共 18 份，包括完整 JSON 存档。

```bash
timeout -k1 9 bash hot-probe.sh "$D/probe-base" hot-base
timeout -k1 9 bash hot-probe.sh "$D/probe-modes" hot-real
```
