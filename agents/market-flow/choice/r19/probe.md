# R19　双账户、R17 Simple 与 Real 的配对复验

[探针](probe.rs)复用[原五股夹具](../../../market-emergence/setup.rs)、[真实分钟与买卖五档聚合](../r17/facts.rs)。R17 Simple 和 Real 保持 500 散户、25 机构、两类持股权重 47% 与 53%。新 Simple 每股一对独立账户，共 5 散户、5 机构，持股权重分别 40% 与 60%，现金按对应底仓开局市值确定。均含一个不交易的玩家，零游资，不使用 ETF、平准基金或企业经营。沿用原价、一分钱一档、百股买入、T+1、分板块涨跌停、原始费用和关闭价格笼子的对照环境。两种 Simple 的总账户数、资金分配与行为均改变，不能把所有差异归为某个算法参数。追加同配置关闭机构主动通道，用于区分集中执行的影响。

## 复验

从当前工作树的本目录运行 Bash。两个独立构建分别对应 76d747bb0 和当前 R19 代码，均用 Cargo smoke、simulation-diagnostics。若没有缓存库，按 [R17 构建方法](../r17/probe.md) 在两棵独立树使用不同 target 编译，所有目录放在用户缓存。D 需要新目录。每组 12 种子，种子为 7、13、42、89、503、607、709、2001 至 2005，每局五股、五个交易日。禁止回用已有的组输出目录。

```bash
set -eu
export D=$(mktemp -d /data2/home/baiyifan/.cache/stock_market_game/verify-r19.XXXXXXXX)
export TMPDIR="$D/tmp"
mkdir "$TMPDIR"
R17=/data2/home/baiyifan/.cache/stock_market_game/astra-r17
R19=/data2/home/baiyifan/.cache/stock_market_game/astra-r19
bash link-probe.sh "$R17/target/smoke" "$D/probe17" --cfg old_simple
bash link-probe.sh "$R19/target/smoke" "$D/probe19"
bash link-probe.sh "$R19/target/smoke" "$D/probe-passive" --cfg r19_passive
flock "$D/lock" timeout -k1 294 bash batch-probe.sh "$D/probe17" simple
flock "$D/lock" timeout -k1 294 bash batch-probe.sh "$D/probe19" dual real
flock "$D/lock" timeout -k1 294 bash batch-probe.sh "$D/probe19" dual-repeat
flock "$D/lock" timeout -k1 294 bash batch-probe.sh "$D/probe-passive" passive
timeout -k1 9 bash verify-probe.sh "$R17"
flock "$D/lock" timeout -k1 40 bash summarize.sh "$D/dual" "$D/roles"
flock "$D/lock" timeout -k1 40 bash summarize.sh "$D/passive" "$D/passive-roles"
```

旧版探针仅接受 simple，默认新版探针接受 dual 与 real。关闭主动通道的探针只接受 passive。先检查每个批次退出状态，再核对手头的缓存基线。任何角色出现自成交、跨股委托、逐户资金与股份不守恒、当日卖出超出隔夜底仓、逐笔成交总量超出受理量、主动旧单、逐日交割量与日 K 不符或新 Simple 的日终存档往返字节不同都应使相应的双账户实验失败。现金漂移包含买卖本金和费用，不能据现金减少认定亏损。守恒验证不表示没有未成交或被拒绝的意图。

## 数据口径

六份固定文件 csv、minute、depth、flow、ledger 与 save 沿用 [R17 文件语义](../r17/probe.md)。核对 simple 和 real 各 12 个种子的这六份输出，逐字节比较包含完整 JSON 存档，不排序、不筛字段。所有组另输出 open，记录真实日 K 的开盘分价，全天零成交时按引擎日 K 表示。双账户独有的表如下。

- active 按日、股、拍记录机构主动买、主动卖、散户主动买、主动卖股数。集合成交不标主动方。每个交易日各股 255 拍，连续竞价为 16 至 252 拍。按 [ADR-0042](../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md)，maker 为卖腿，taker 为买腿，实际主动方另读 Execution.side。合计须与异户主动分钟量逐拍对应。
- orders 每日按股票和真实订单号记录受理量 accepted、当拍实际主动成交量 active、其他成交量 other 和实际主动成交的不同分价数 levels。other 包含被动成交和集合成交。未成交单保留零成交量。若同一委托先主动部分成交、再被动成交，两部分分别记录。levels 大于一代表跨分价成交。主动成交不能由挂单价格或委托股数反推。
- accounts 逐户核对当日隔夜持仓、收盘持仓、期初现金、收盘现金、买卖成交量和对应实付费用。价格、现金、费用以分计，数量以股计。对各股按 StockId 排序后对应名册中同类账户的次序，成交须有真实双腿。
- [角色统计](role_summary.rs)在 roles.csv 中只对连续期新受理订单分档。机构的 300–1,000 股和 5,000–10,000 股仅代表申报规模区间，主动性由成交确认。若有资产约束裁量或补挂被对手成交，不能由申报量直接确定策略意图。active_ge2000 为单张主动实成至少 2,000 股的受理张数，与每分钟合计达到 2,000 股不同。multi_level 为主动实成跨价委托数。inventory.csv 按种子和账户将每天收盘现金、持仓与首日开盘资产比较，drift_pct 为百分数，逐日检查期末与下日开盘资产衔接。

## 机构计划的同开局对照与价格变化

在完成上面的双账户和关闭主动计划两组后，在本目录依次执行以下命令。

```bash
timeout -k1 9 python3 -B -m unittest discover
ruff check --no-cache *.py
flock "$D/lock" timeout -k1 90 python3 -B control.py "$D"
flock "$D/lock" timeout -k1 90 python3 -B impact.py "$D"
```

control.csv 核对两组首日证券、账户、类别、股数与现金、开局昨收及各交易日期，并分种子汇总。
impact.csv 按机构受理股数分档，只选连续竞价中确有机构主动成交的分钟。基准为同一半日此前最近的成交价。
now_cents、after5_cents 分别为本分钟末、五分钟后相对基准的变化，买入取正方向为上涨，卖出取正方向为下跌。
无量分钟沿用当前半日最近成交价。半日内缺少此前成交或后五分钟不完整时剔除。
same_direction、still_ahead 为两时点变动严格为正的样本数。区间内所有其他成交都保留，无法据此识别单笔订单的净影响。
