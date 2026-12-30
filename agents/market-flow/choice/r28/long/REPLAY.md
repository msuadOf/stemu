# 复核种子 2001 的 40 日高价路径

四个版本沿用 R25 的组合和 R26 的退出学习。current 按当时持股计算低吸基础量，opening 按开局持股计算，a 取两者较小值，b 再加做 T 库存预算。每条路径从同一开局独立演化。只模拟一个种子，跨日观测有相关性。实验配置见 [setup.rs](../../r20/probe/setup.rs) 和 [R28 实验](../experiments/)。高价指 600610 的开局价为 200 元，000812 同比例缩放到 75.50 元。

## 复算步骤

在本目录运行。四个版本的原始轨迹分别放在 long 下的同名子目录，每版包含 2001.csv、2001.minute、2001.log 和 2001.plans。结果目录必须尚未创建。仅依赖 Python 标准库和仓库中的既有核算工具，四个子进程各处理一版。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r28
export TMPDIR="$R/long-tmp"
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec 'python3 -B -m unittest test_study & a=$!; ruff check --no-cache . & b=$!; wait "$a"; wait "$b"'
flock "$R/lock" timeout -k1 294 python3 -B study.py "$R/long" "$R/long-check"
```

对比 25 日矩阵与长样本时，先验证每一份短样本都是对应长样本的前缀，四组并行。current 和 opening 使用历史轨迹。

```bash
timeout -k1 9 bash -ec '
dirs=("$R/../astra-r26/learn/arm-317" "$R/a/arm-316" "$R/a/arm-317" "$R/b/arm-317")
versions=(current opening a b)
pids=()
for n in 0 1 2 3; do
  (
    for ext in csv minute log plans; do
      f="${dirs[n]}/2001.$ext"
      test -s "$f"
      cmp -n "$(stat -c%s "$f")" "$f" "$R/long/${versions[n]}/2001.$ext"
    done
  ) &
  pids+=($!)
done
rc=0
for p in "${pids[@]}"; do wait "$p" || rc=1; done
exit "$rc"
'
```

## 表格与边界

沿用 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的成交腿语义。价格和金额都用分，数量用股。pct 表示百分数，bp 表示基点。空白比例表示没有分母。日序从 1 开始。版本间比较描述整个路径，不能把后段差异全部归因于同一笔报价。

- [days.csv](results/days.csv)、[markets.csv](results/markets.csv)、[owners.csv](results/owners.csv) 复用 [R27 长窗核算](../../r27/long/REPLAY.md)，只看 000812。做 T 受理与成交分别统计，含低吸和窄幅报价。第 26–39 日新增买入的 next_sold 按本户能卖的隔夜新增批次 FIFO 估算，初始底仓最后冲销。成交可归属的次日退出范围为 min_next 至 max_next，到第 40 日退出范围为 min_exit 至 max_exit。第 40 日新增另列，不计入次日退出率。无成交时沿用收盘估值，无法保证按该价变现。
- [legs.csv](results/legs.csv) 按 000812 第 26–40 日的成交分解每个机构的做 T 和方向计划买卖腿。T_net 与 P_net 为各自动机的买量减卖量。没有扣除第 25 日之前买入后卖出的旧仓，不能用净量反推策略的风险预算余额。卖腿动机和被冲销批次是两种归属。当天卖出量始终不能超过本户本股前日持股。
- [stock_windows.csv](results/stock_windows.csv) 分五股及汇总，覆盖第 1–25、26–40 和 1–40 日。first_touch 为窗口内首次在跌停价实际成交的绝对日序。missing_bid 统计每天 237 个连续竞价分钟里拍末缺买一的次数。frozen60 统计同一半日连续至少 60 分钟没有成交且拍末缺买一的股票日。two 为同分钟内异户主动买和主动卖都发生的次数。drawdown_pct 含窗口前收，按收盘峰值计算。汇总行只累计可相加字段。
- stock_windows 的 eligible 含本窗口中有次日可观察的机构买入，逐股排除窗口末日。所以前后两窗合计缺少第 25 日买入到第 26 日的这一批。FIFO 历史不因分窗重置。unexited 为次日尚未退出股数，max_next 按同户同股次日真实卖出量限制。sold_pnl 为已退出部分的含费损益，open_pnl 为其余股数按次日收盘估值的损益，total_pnl 为两者合计，total_bp 按对应批次含费成本计算。它们与 owners 中按第 40 日结算或估值的批次结果使用不同时间点。
- position_pnl 包含存量持股。按日计算前一日持股的市值变化，加上当日买入的收盘市值减含费支出、卖出净收入减对应收盘市值。在 000812 分户复核第 26–40 日累计值与期末持仓市值减期初市值加净现金流一致。与新增批次损益有重叠，不可相加。只计交易和持仓，不计分红或其他现金收入。

每版核对 25 户 × 5 股开局持仓，由首日收盘持股减实买再加实卖反推，除 current 外另查 J27 开局记录。O 逐笔与 L 交割核对量价。按拍累加成交后再核对每条计划的 held 快照。Trace 只记录计划出现和变化，未给所有账户提供完整逐日持仓快照。另查五股前收均与前一日收盘衔接，夹具关闭企业经营、ETF 和平准基金。本核验不处理除权引起的股数或参考价变化。
