# R27 机构低吸与库存风险图廊

[离线总览](/data2/home/baiyifan/.cache/stock_market_game/astra-r27/gallery/index.html)打开后可以直接切换对照、选择交易日和逐拍核对。使用支持 DecompressionStream 的浏览器。复制时保留总览及两个分时子目录的相对位置，无需启动服务器。

## 怎样读图

- [R25 组合](/data2/home/baiyifan/.cache/stock_market_game/astra-r27/gallery/base/index.html)和 [R26 学习](/data2/home/baiyifan/.cache/stock_market_game/astra-r27/gallery/learn/index.html)各有一组基线与加入开局股数预算后的双版本分时。每组包括 27 个种子、原价及 600610 初价 200 元两档、5 只股票、25 日，共 6,750 对股票日。做 T 受理与实成沿用[原始买腿核对](../../r25/charts/README.md)，计划子单和同拍追卖定位见[同步事件](../../r24/charts/README.md)。
- 展开「27 种子汇总」查看两档价格下双向成交、连续缺档、触跌和次日退出。各自矩阵按 arm-16、17、316、317 依次对应原价基线、原价候选、高价基线、高价候选。引用 [R26 盘口表](../../r26/tail/REPLAY.md)的全样本，按本轮各组的基线和候选解释 both、learn。触跌按跌停价真实成交统计。次日退出率为前 24 日全部机构新增股数中按新增隔夜批次 FIFO 归属到次日实际卖出的比例。
- 40 日复盘使用 200 元组，种子 2001，000812。按钮可切换 4 对路径。前两对对应分时矩阵，另两对单独检查 main 和可见价风控。各自重新演化，账户资金和价格路径可能早已不同。这组长局不能代替多种子对照。
- 点击折线或拖动交易日滑块，同步显示当日两版逐拍成交末价、拍末缺买一和机构 512 做 T 买入标记。移动指针或用第二个滑块核对买卖一与成交股数。每日按开盘集合竞价成交拍、237 个连续竞价分钟、收盘集合竞价成交拍共 239 个点展示。无成交处留白。缺买一仅统计连续竞价，不表示拍内始终没有买单。
- 单户汇总的新增、次日退出和浮盈亏限定第 26–39 日买入的全部批次，分母为同股所有机构同期买入。未售部分按第 40 日收盘价估值，不能据此推断可以按该价出售。第 40 日持仓包括旧库存，实际卖出也可能归属旧批次。股数、成交和现金核算复用 [R26 长局复核](../../r26/tail/tail.py)，只读原始模拟交割。

## 复验

从本目录执行。R 指向已有独立模拟输出且没有 gallery 的缓存目录。每组需四个 arm 的原始文件、risk-results、metrics-results 及 tail/groups.csv。长局需 long 下的 both、baseNew、learn、learnNew、main、mainNew、visible、visibleNew，各有 2001.csv、2001.minute 和 2001.log。Web 的 node_modules 提供 Playwright，使用本机已有 Chromium。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r27
export TMPDIR="$R/view-tmp" NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec 'python3 -B -m unittest test_gallery & a=$!; ruff check --no-cache . & b=$!; node --check verify.cjs & c=$!; wait "$a"; wait "$b"; wait "$c"'
for variant in base learn; do
    flock "$R/lock" timeout -k1 294 python3 -B gallery.py "$R" "$variant"
done
flock "$R/lock" timeout -k1 294 bash -ec '
    python3 -B gallery.py "$R" index
    node verify.cjs "$R/gallery"
'
```

每个子页使用 24 进程处理分时与逐笔，生成时并行执行两个价格组的 Chromium 核验。总览用 8 进程核对全部 40 日交割、日期、分时、买腿和缺档，矩阵对应的长局还核对前 25 日的日线及分钟文件前缀。Chromium 检查可展开汇总、320 个股票日的逐拍数量与日期联动、宽窄屏，最后并发打开两套分时，每页 12 路解压并核对所有股票日。
