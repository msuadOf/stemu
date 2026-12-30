# R37　低吸后的十五拍

[打开离线图廊](file:///data2/home/baiyifan/.cache/stock_market_game/astra-r37/gallery/index.html)。顶部选择股票日与对照方案，点击分时图或拖动滑块同步查看两个版本的盘口、逐笔和申报。点“复核”“技术分”“跳价”切到两图下一次相应记录。下方按种子列出同价档的七组配对，再列全部股票日。点全样本表末列的跌幅，可回到对应成交拍并打开买一、卖一。

## 三个入口

1. 种子 1280031652，原价 300260 第 1 日。09:42，287 户在 36.93 元主动买入，5 笔成交合计 2,700 股。09:46 首次复核时，wait_budget 仍以 PositionRisk 为由想减仓 12,800 股，新报 800 股，截至收盘成交 0 股。intent_hold 保留持仓。点紫色框中的 09:42 回看五笔实成。这里计的是减仓目标，真实卖出仍受可卖老仓等条件约束。
2. 同种子高价 600101 第 1 日第 60 拍。wait_budget 采样的 28 户技术分均为 −36，tech_div 的 28 户得到 28 个分数。36 户 DipBuyer 得 −1,413，354 户 Momentum 得 +247。每 60 拍抽样一次，只数本股均线和 RSI 均可用、技术权重非零的散户，同拍同户重复记录只计一次。不同版本此前已经独立交易，不能把两图分数差全部归因于权重。
3. 选择全样本表“高价 · 等待与预算”的最大单跌。种子 1397048164，300260 第 15 日第 58 拍，381 户主动卖给 323 户 400 股。送达前买一 77.34 元、卖一 87.81 元，这一笔相对上笔 87.81 元下跌 11.92%。当分钟仅一笔，分钟振幅为 0 bp。打开的买卖一曲线采用拍末读数，橙色提示采用该主动单送达时的快照。

## 样本与口径

- 主六组外加 wait_adapt。全程变化、报价组合都含多项配置变化。等待反馈比较 cage_wide10 与 wait_budget。仅加预算比较 wait_adapt 与 wait_budget。买入记忆、技术分歧、两项叠加的左侧均为 wait_budget。固定种子、价档、股票和日期，先前的价格和持仓可以不同。
- 首三例是看过数据后选取的行为样本，随后按各组最大单跌加入股票日，相同股票日只放一次。尚未出现的种子与价档组合，用第 14 日 600101 补齐。单例仅解释机制，七种子配对与全样本表分别列出每价档、每方案的 125 和 875 个股票日。
- 买卖双方采用 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的方向语义。图中主买、主卖独立读取 O 与 F31.Execution.side，集合不归主动方向。按委托编号、股数、账户、提交拍与成交拍核对全日成交流水。≥100 bp 事件只取同半日连续竞价相邻两笔，含同拍，按主动订单号区分扫档和换单。
- 低吸复核按 DipBuyer、PositionRisk 主动买入的成交拍计，同户同股同拍多笔合并。按同日 15 拍内首次同股 R31 计分母，午休沿用引擎时钟。仍以 PositionRisk 为由想减仓计反手。只有 I37 确认原买入拍、最近一笔价格和保留决策的记录才标记“记忆生效”。新报和截至收盘实成另按账户、股票与原始申报拍追踪。

## 复验

在本目录运行。原始日志和汇总须来自相同的冻结版本。将 stats 设为含 summary.csv 与 final、fill、follow 的目录。只依赖 Python 标准库、仓库已有的 Playwright 和本地 Chromium。浏览器通过 DecompressionStream 解压内嵌数据，断网可用。

```bash
set -euo pipefail
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r37
export TMPDIR="$R/tmp/gallery"
export NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules
mkdir -p "$TMPDIR"
work=$(mktemp -d "$TMPDIR/check-XXXXXXXX")
stats="$R/pre"
timeout -k1 9 /usr/bin/python3 -B -m unittest
flock "$R/lock" timeout -k1 150 /usr/bin/python3 -B gallery.py "$R" "$work/out" "$stats"
cmp "$work/out/index.html" "$R/gallery/index.html"
flock "$R/lock" timeout -k1 100 node browser.cjs "$work/out" "$work"
```

本轮 11 项短测通过。16 路核对 22 个股票日的 154 条路径，共 45,961 笔成交、465 次符合口径的首次复核和 162 次至少 100 bp 的跳价。Chromium 离线并行验收 1400 × 920 与 390 × 844，两种视口分别遍历 22 × 7 个对照，检查共用百分比刻度、七种子双价、14 个最大单跌跳转、原始买单回看、技术抽样和无外部请求。单文件 474,146 字节。

自查仅改动本研究目录，沿用既有连续竞价和集合时钟、成交单位及方向分离，不改变撮合、行情或交易者策略。该回放为分钟拍样本，盘口只含拍末和跳价主动单送达前的买一、卖一，不能还原两拍之间的完整队列。
