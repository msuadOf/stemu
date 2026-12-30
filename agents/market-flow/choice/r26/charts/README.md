# R26 风控与退出能力离线分时图廊

[打开总览](/data2/home/baiyifan/.cache/stock_market_game/astra-r26/gallery/index.html)。两组实验分别比较，左侧为基线，右侧为候选。每组含原价与 200 元两档、27 个种子、5 只股票、25 个交易日，共 6,750 对股票日。200 元指 600610 的初价，其他股票等比缩放。价格以元展示，数量以股展示。全部为 Real 模拟。

| 子目录 | 基线 arm-16 和 arm-316 | 候选 arm-17 和 arm-317 |
| --- | --- | --- |
| [bug](/data2/home/baiyifan/.cache/stock_market_game/astra-r26/gallery/bug/index.html) | 本地 main | 可见价风控 |
| [learn](/data2/home/baiyifan/.cache/stock_market_game/astra-r26/gallery/learn/index.html) | R25 精细等待与参考价重评组合 | 组合上增加退出能力学习 |

用支持 DecompressionStream 的浏览器直接打开。离线复制时保留两个子目录与总览的相对位置。子页数据内嵌，支持定位股票日、缩放、[方向计划子单](../../r22/charts/README.md)和[同步杀跌事件](../../r24/charts/README.md)联动。沿用的 daily.csv 中 base 和 memory 分别指本组的基线和候选。

## 如何核对重点样本

- 总览上方为 200 元组、种子 2001、000812 第 21–25 日。点击可跳转至对应双版本分时。各格以当日各自昨收计算相对涨跌幅，共用纵轴。没有成交的拍留白。触跌要求跌停价有真实成交。沿用 [R25 核算](../../r25/charts/README.md)，根据买腿统计做 T 买单受理和异户实成，含被动、主动和集合竞价成交。总量按全部账户单边成交统计。做 T 买入股数不能视为当日回转卖出股数。
- 中部依次呈现两组的四条延长路径。40 日回放的前 25 日日线逐字节核对，另核对重点五日的机构做 T 买入、全股成交量、跌停价成交量和收盘价。第 21–40 日可选择任一收盘价查看交割。按[逐户核算](../../r25/loss/exposure.py)从 O、L 记录核对实际买卖腿，做 T 买量为全部机构成交买腿。根据 I 中账户 512 第 1 日收盘持仓，逐日滚动该户全部买卖，检查当天卖出不超过前日持仓。该户全部卖出可含旧仓，不能直接当作某个新买批次的 T+1 退出。延长样本单列，不计入 25 日矩阵。
- 下部为独立的 R25 仅参考价重评旧轨迹。按[原有时钟和风险公式](../../r25/clock_audit.py)，核对第 31 日第 17 拍之前没有成交，取第 16 拍末卖一和该户当时的风险门槛复算。事后通过同一委托编号核对 512 户被动分笔成交，并检查前一拍该价位存在异户卖单。后续成交只用于复核。另列本轮风控组两条真实回放各自的第 16 拍末盘口。此处为固定盘口的局部判断，不能当作 main 在第 31 日必然走出的行情。

## 复验

在本目录执行。仅使用缓存内已有轨迹，生成到新的 gallery，拒绝覆盖。R 下 bug、learn 各需四个 arm 目录及 risk-results 的 events.csv、summary.csv。bug/long/main、bug/long/visible、long/both 与 long/learn 需 2001.csv 和 2001.log，前两者另需 2001.minute。相邻 astra-r25/long/decay 需 2001.minute 和 2001.log。NODE_PATH 指向 Web 已安装的 node_modules，使用既有 Chromium。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r26
export TMPDIR="$R/view-tmp"
mkdir -p "$TMPDIR"
timeout -k1 9 python3 -B -m unittest test_portal test_witness
ruff check --no-cache .
for variant in bug learn; do
  flock "$R/lock" timeout -k1 294 python3 -B portal.py "$R" "$variant"
done
flock "$R/lock" timeout -k1 294 bash -ec '
  python3 -B portal.py "$R" index
  node verify.cjs "$R/gallery"
'
```

各组生成使用 24 个进程核对分时、逐笔和做 T，内嵌数据通过 R24 双页 Chromium 验证后再替换版本标记。总览用 8 个进程读取四条重点路径和四条延长路径。最终 Chromium 验收检查总览宽窄布局、20 条直达链接、80 格库存明细和历史风险复算。两个子页并发，每页 12 路解压复核所有股票日。单独复验时可在 verify.cjs 命令末尾追加 home、bug 或 learn。
