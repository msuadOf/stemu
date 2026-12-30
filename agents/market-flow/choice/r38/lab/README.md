# R38 复验

研究树基于 720c3abb6，探针基于 c49cddcd5，按 [prepare.sh](prepare.sh) 顺序叠加 R37、人数参数、做 T 竞争、代价上限、集合卖量和 TO34。变更仅存在于研究夹具。生产引擎、撮合、Simple、公司经营、ETF、平准与存档协议均未改。所有市场使用 Real，ETF、平准和企业经营关闭。证券交易规则沿用原有游戏简化，R38 未改涨跌幅、T+1、集合撮合或价位制度。真实交易所规则和当前缺口见[交易规则](../../../../../docs/trading-rules.md)。

## 重建

在研究树根用 Bash 执行。选择同级空缓存目录，旁边需保留 astra-r37 的完整实验缓存。另见[规模独立构建](../scale/README.md)，实际规模实验用的是仅含人数和股本改动的 R37 版本。下列命令重建做 T 和开盘组合实验。每个长批单独占用同一把锁，进程树硬上限 294 秒，普通测试 9 秒。

```bash
set -euo pipefail
export H="$PWD/agents/market-flow/choice/r38"
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r38-replay
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir "$R"
mkdir -p "$R"/{tmp,log,run,confirm/log,confirm/run}
cp "$H/../r37/lab/seeds" "$R/log/seeds"
cp "$H/../r37/lab/confirm" "$R/confirm/log/seeds"
ln -s "$R/run/probe" "$R/confirm/run/probe"
ln -s "$R/../astra-r37/base" "$R/base"
ln -s "$R/../astra-r37/confirm/base" "$R/confirm/base"
git worktree add -q --detach "$R/probe" c49cddcd5
bash "$H/lab/prepare.sh"
temp=$(mktemp -d "$R/tmp/reassembly-XXXXXXXX")
git -c checkout.workers=16 worktree add --detach "$temp/probe" c49cddcd5
R="$temp" bash "$H/lab/prepare.sh"
git -C "$R/probe" status --porcelain > "$R/log/touched"
timeout -k1 9 bash "$H/lab/verify.sh" "$temp"
git -C "$temp/probe" apply -R "$temp/undo.patch"
git worktree remove "$temp/probe"
timeout -k1 9 bash "$H/lab/check.sh"
bash "$H/lab/build.sh"
bash "$H/lab/run.sh"
for sample in confirm seeds; do
    flock "$R/lock" timeout -k1 294 bash "$H/lab/evaluate.sh" "$sample"
done
```

- [实验设计](../plan.md)与[开关矩阵](config.sh)按同价档同种子比较。市场运行划为 70、42、70、42、42 路。每组 14 个进程，一次只改变预定开关。首批 70 路完成后因机器负载拆分后续调度。主批 154 局、确认批 112 局，各局 5 股 25 日。规模另有 30 局。主、确认各含一个从 R37 借用的 base，仅供核对同尺度公司财报，未把它计为 R38 新局或机制对照。
- [evaluate.sh](evaluate.sh) 每项各 14 个进程。复用 [R37](../../r37/lab/README.md) 的 market、flow、follow 及 shock 复核，按 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 核对 Execution 的买卖腿和主动方向。重放按 [report.py](report.py) 核对主、确认 combo 和 cost_combo，并核对主批 wait_budget。按股票分开比较跨线程送达流，保持同股顺序。
- 两档以 600610 初始昨收 7.55 元和 200 元标记，现金参数、公司金额随尺度变化，股票股数和 0.01 元价位不动。两档的开局前史未逐股冻结。每批每组每档 875 个股票日，207,375 个连续竞价股票分钟。连续竞价第 16 至 252 拍，136 拍为午后首拍。双向要求同拍主动买卖都实成。缺买一按拍末计数。冻结日须在同半日内连续至少 60 拍无买一且零成交，详见 [book](../../r26/tail/tail.py)。
- 日振幅计入集合，零量日计零。分钟振幅只算有量的连续竞价分钟，另列 minute_all_p90 含无量分钟记零。两者均以昨收归一化，单位 bp。跨拍只有一次成交的分钟可能振幅为零，同时与前笔相差很大。jump100 计同股同日同半日连续竞价相邻两笔绝对变动至少 100 bp 的次数。drop_bp 为最负一笔，必须确有符合阈值的向下样本。价格原始列为分。[tails.py](tails.py) 区分成交变动方向、主动角色、同一主动单扫档与每万对跳价。主动买也可能比前笔低。
- t_pct 的分母是连续竞价做 T 新单，含随后拒单，分子是截至收盘至少成交过一次的订单，部分成交仅计一张。t_active 是首笔即主动的订单。changes 的 down、same、up 按每价档七个同种子配对，median 为候选减对照的中位数。无量率和成交率的差以百分点计。case 的 worst_down_ge100_bp 空值表示未发生至少 100 bp 的下跌。
- 研究开关、个人偏好参数均未经过真实 A 股行情标定，不支持生产存档迁移。本轮验证目标为实验复现和行为诊断，未跑全仓回归。
