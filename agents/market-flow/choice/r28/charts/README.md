# R28 机构低吸预算与盘口缺档图廊

用支持 DecompressionStream 的浏览器打开[总览](/data2/home/baiyifan/.cache/stock_market_game/astra-r28/gallery/index.html)。总览和两个分时子页自带数据，复制时保留目录结构，可离线浏览。

## 从矩阵定位到成交

- [对照 A](/data2/home/baiyifan/.cache/stock_market_game/astra-r28/gallery/a/index.html)比较 R27 开局持仓和 A 持仓取小。[对照 B](/data2/home/baiyifan/.cache/stock_market_game/astra-r28/gallery/b/index.html)比较 A 和 B，B 在 A 上增加独立做 T 风险预算。每组均有 27 个种子、两档价格、5 股、25 日，共 6,750 对股票日。200 元指 600610 的初价。A 在两组重复出现，汇总请勿相加。
- A 只修改低吸买腿基础数量，取开局与当前在手股数的较小值。当前在手使用 `acct.shares`，不计挂卖余量，也不等同于 T+1 可卖股数。两份分时子页的做 T 买入「受理」对应 `O` 记录的 `Submitted`，可能包括同拍被拒的申报，不能等同成功入簿。异户实成另按成交量核对。
- 展开「27 种子汇总」可查双向成交、缺买一、冻结、触跌、零成交、次日退出和未售。双向成交要求一分钟内有主动买与主动卖的异户成交。连续缺买一至少 60 分钟计为连续缺档日，同一段无成交计为冻结日，午休分段。触跌按跌停价有成交统计。次日退出以第 1–24 日各机构实际买入的全部新增股数为分母，FIFO 归属到同户同股隔夜新增批次。次日未售是分母减去已退出股数，未售收益按未售部分成本与次日收盘价计算，不能视作实际变现。口径见 [R26 盘口表](../../r26/tail/REPLAY.md)。
- 高价组种子 2001 的热图展示 5 股前 25 日。每格为 237 个连续竞价分钟末缺买一的次数，中点表示 0，绿线表示触跌，金线表示全天零成交。悬停查看双向分钟，点击 A 或 B 对照中的日格进入该股票当日分时。历史对照 R26 → R27 仅供查看，不链接到其他研究轮次。买腿、异户成交和同步追卖定位沿用 [R25 逐笔核对](../../r25/charts/README.md)。
- 000812 的 40 日复盘跟随对照切换。点击折线或滑动日期查看当日真实成交与机构 512 的做 T 买入。开盘、237 个连续竞价分钟、收盘共 239 个点，无成交留白。按拍末统计不能推断拍内挂撤变化。第 26–39 日买入窗口的次日退出按新增批次归属，仍未售出的部分在第 40 日按收盘价估值，期末持仓包括旧仓。各版本独立演化，单个样本不代表多种子结论。

## 生成与验收

从本目录执行，R 为独立缓存目录。a、b 分别需要 arm-16、17、316、317 的原始文件和 risk-results 下的 events.csv、summary.csv。总览还需要两组各自的 metrics-results/metrics.csv、tail/groups.csv、tail/seeds.csv，以及 long 下 current、opening、a、b 各自的 2001.csv、2001.minute、2001.log。生成器拒绝覆盖已有图廊页面，历史轨迹只读。Playwright 使用本机现有 Chromium。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r28
export TMPDIR="$R/view-tmp" NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec 'python3 -B -m unittest test_dashboard & a=$!; ruff check --no-cache . & b=$!; node --check verify.cjs & c=$!; wait "$a"; wait "$b"; wait "$c"'
for key in a b; do
    flock "$R/lock" timeout -k1 294 python3 -B dashboard.py "$R" "$key"
done
flock "$R/lock" timeout -k1 294 bash -ec '
    python3 -B dashboard.py "$R" index
    node verify.cjs "$R/gallery"
'
```

每组用 24 进程处理分时和逐笔，两个价格组并行核验。总览并行核对四份长局的日期、交割、库存和拍末盘口。两组矩阵对应的长局检查前 25 日日线和分钟文件前缀，并核对五股汇总与第 21–25 日的 000812 买入。Chromium 核对热图、汇总、库存和日期联动，生成宽窄屏截图，随后并发访问两份分时，每页 12 路解压并校验所有股票日。
