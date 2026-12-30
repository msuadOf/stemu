# R25 买价重评离线图廊

[打开总览](/data2/home/baiyifan/.cache/stock_market_game/astra-r25/gallery/index.html)。总览可直接定位 200 元组、种子 2001、000812 第 21–25 日。四行分别为 R22 统一、仅精细等待、仅参考价重评和两者组合。每个小图按该版本当日昨收计算涨跌幅，共用纵轴。圆点表示有成交的拍，金色表示其中有做 T 异户买入实成，空白处没有成交。点任一格会打开对应股票日的双版本分时对照。左侧均为 R22 统一，右侧为所选实验。总览的 R22 统一行默认对照仅参考价重评。

三组图廊各含两档价格、27 个种子、5 只股票、25 个交易日，共 6,750 对股票日。每组独立 HTML 直接打开即可，离线转移时保留总览与三个子目录的相对位置。需用支持 DecompressionStream 的浏览器。全样本图廊按日解压，支持切换共用涨跌幅轴、局部放大、同步杀跌定位和方向计划子单联动。图上以元显示价格，以股显示数量。价格组代号 200 指 600610 的初价，其他股票等比缩放。

- **做 T 买入**依据 [R20 的 O 记录](../../r20/probe/origin.rs)中 InstitutionIntraday 的真实买腿统计。受理和异户实成分别计股数，后者含主动、被动和集合竞价成交。按日、股票、账户、受理拍核对每笔买单余量、成交时序和委托编号。下方方向计划子单表沿用[原口径](../../r22/charts/README.md)，只列连续竞价受理的 InstitutionPlan 子单，两处涵盖的策略不同。不能将做 T 买量当成当天回转卖量，亦不能据此推断 T+1 退出。
- **总量和触跌**按当日该股所有账户的单边成交计，含集合竞价。用各笔成交股数核对日线，再用[分时和交割核算](../../r20/metrics/README.md)核对交易日、价格、股数与真实触跌。无成交日沿用昨收，图中无成交点。所有价格均为模拟行情。
- **同步杀跌**保留 [R24 定义与索引](../../r24/charts/README.md)。图廊不按成交腿推测主动方向，按 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 区分方向与买卖腿。实际路径可能早已分化，同一拍不保证面对相同盘口。图廊不改变游戏状态及交易规则。

## 复验

在本目录执行。R 为本轮缓存根，uniform、pace、decay、both 均已准备好 17、317 对应的模拟轨迹。后三个目录的 16、316 分别指向 uniform 的 17、317，要求各自有完整的 risk-results。每个对照页先在缓存临时目录从只读输入独立生成，再写到 R/gallery 下，禁止覆盖已有输出。NODE_PATH 指向 Web 现有 node_modules，使用已安装的 Chromium。无需下载外部数据。

```bash
set -eu
export TMPDIR="$R/view-tmp"
mkdir -p "$TMPDIR"
timeout -k1 9 python3 -B -m unittest test_portal
ruff check --no-cache .
for variant in pace decay both; do
  flock "$R/lock" timeout -k1 294 python3 -B portal.py "$R" "$variant"
done
flock "$R/lock" timeout -k1 294 bash -ec '
  python3 -B portal.py "$R" index
  node verify.cjs "$R/gallery"
'
```

逐笔及分时核算使用 24 个进程。每组生成时用 Chromium 两页同时从内嵌逐笔数据复算同步杀跌、对照 daily.csv 的 13,500 行摘要并核对交互。总览生成用四个进程重新读取四版重点样本。最终验收检查总览宽窄视口、20 个定位链接，三页并发、每页 12 路解压，全量核对内嵌做 T 统计与股票日价格、成交量及版本联动。
