# R29 分时与买盘图廊

[打开离线图廊](/data2/home/baiyifan/.cache/stock_market_game/astra-r29/gallery/index.html) · [直接打开双版分时](/data2/home/baiyifan/.cache/stock_market_game/astra-r29/gallery/trial/index.html)

## 双价矩阵

总览上四行按档位、版本汇总，每档每版 27 个种子、5 股、25 日。末两行跟随选中的价格和种子变化。200 元为 600610 的开局价，另外四只证券按相同比例缩放。只比较 main 和「折价卖一」两条独立轨迹，不在此处混入 R28 B。

- 在「缺买一」「双向成交」「双边空簿」之间切换，每格是一个股票日的分钟数。上边线标记冻结，左侧标记实际触跌，下边线标记全天零成交。窄屏可左右滑动。
- 选择日格，按相同股票与日期查看两版 237 分钟的盘口状态。悬停或拖动指针核对同一分钟。拍内先成交再缺档的情况单独着色，拍末缺买一无法证明整拍都没有买盘。
- 通过「打开双版分时与逐笔委托」进入分时页，查看开盘集合、连续竞价和收盘集合的 239 个时点。可以切换涨跌幅轴、局部放大和重点时段，查看方向计划和做 T 买入。分时页沿用 [R25 的逐笔归因](../../r25/charts/README.md)。Submitted 可能包含同拍被拒的申报，不能据此判断挂单持续时间。
- 双向成交分钟须同时有异户主动买和主动卖的实际成交。跨股 CV 按五股分别累计双向分钟，计算总体标准差与均值之比，均值为零时不显示比值。CV 低只说明分布均匀，仍须查看绝对活跃度。长缺档按同一半天内连续至少 60 拍缺买一统计，冻结另要求期间没有成交，按股票日各计一次。触跌要求跌停价实成，全天零成交包括集合竞价。买卖腿与主动方向按 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 解释。

## R28 B 压力样本

第二个页签只显示 R28 B 的高价种子 2001，独立于本轮双价矩阵。来自本轮重放的 6,483 个拍末缺买一股票分钟。6,332 个没有新买申报也没有成交，其中 133 个在退出学习后归零，285 个在预算后归零，5,914 个在这两步之前已经没有正数做 T 候选。

选择股票或分钟类别，再用滑块逐拍查看所有机构的首个退出原因。只看当拍实际观察的机构，若它们原因不同，整拍归为多种原因。尚未到观察时点、到点后没有观察的账户仍列在逐拍户数里。风格表使用全部 147,850 个机构户次。不能把户次和股票分钟相加。

「未暂停的折价机会」按钮只展示按单边卖一实验条件复算且没有暂停的股票分钟。高价种子 2001 的 R28 B 路径共有 3 个，均在 600101 的第 272、526、527 拍。这个筛选未重放成交，不能证明该户愿意申报或能够成交。

## 复验

在本目录执行。先完成[本轮实验](../experiments/)，将 trial/arm-16、17、316、317 的原始轨迹及 trial/risk-results、trial/metrics-results、trial/tail 放在缓存目录下。总览还需要 stress/trace 中配套的 causes.csv、windows.csv、summary.json 与 style.csv。生成器拒绝覆盖已有图廊，复跑应使用新的缓存目录。使用仓库现有 Playwright 及本机 Chromium，不引入依赖。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r29
export TMPDIR="$R/view-tmp" NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec '/usr/bin/python3 -B -m unittest test_gallery & a=$!; ruff check --no-cache . & b=$!; node --check verify.cjs & c=$!; wait "$a"; wait "$b"; wait "$c"'
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B gallery.py "$R" trial 折价卖一
flock "$R/lock" timeout -k1 294 bash -ec '
    /usr/bin/python3 -B gallery.py "$R" index 折价卖一
    node verify.cjs "$R/gallery"
'
```

分时生成器按 24 路核验逐笔、分时和交割。总览另按 24 路重新读取每个股票日，查询 R26 盘口和 R20 跨股 CV 口径，逐种子及总体核对。Chromium 遍历 54 组价档和种子，核验热图、逐分钟状态、压力样本逐拍筛选及跳转，分时页按 12 路解压 6,750 对股票日。整个 gallery 目录可按原结构复制后离线使用，需支持 DecompressionStream 的浏览器。
