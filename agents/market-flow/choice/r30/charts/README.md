# R30 双价盘口与分时复盘

[打开总览](/data2/home/baiyifan/.cache/stock_market_game/astra-r30/gallery/index.html) 后可直接从 600101 高价档的种子 503、第 11 日开始。保留整个 `gallery` 目录，使用支持 `DecompressionStream` 的浏览器打开 `index.html` 即可离线查看，无需启动服务器。

## 如何读图

主屏按同一开局种子、证券和交易日并排展示 `main` 和所选实验。四组整局实验都从开局开始，某天之前的路径可能已经分叉。详细分时页提供下列四组入口。

| 页面 | 与同档同种子 main 相比改动的判断 |
| --- | --- |
| [估值同尺度](/data2/home/baiyifan/.cache/stock_market_game/astra-r30/gallery/value/index.html) | 高价夹具将已有个人估值换算至对应报价尺度。原价作为不变性对照 |
| [独立趋势偏好](/data2/home/baiyifan/.cache/stock_market_game/astra-r30/gallery/trend/index.html) | ActiveTrader 单独抽取五日趋势偏好，保留持仓亏损反应 |
| [固定人数重排](/data2/home/baiyifan/.cache/stock_market_game/astra-r30/gallery/permute/index.html) | 保留每个种子内 ActiveTrader 五日逆向人数，重新分配逆向观点 |
| [方向子单复核](/data2/home/baiyifan/.cache/stock_market_game/astra-r30/gallery/cross/index.html) | 允许符合条件的 Normal 计划在途子单申请撤单，等待真实回执和下一次决策 |

每档每版有 27 个种子、5 股、25 日，共 3,375 个股票日。双价每组 6,750 对，四组共 27,000 对、54,000 幅分时，其中 `main` 在四组内重复。按版本、档位和样本去重为 33,750 个股票日，不能当作独立同分布观测。200 元是 600610 的初价，600101 同档初价为 296.69 元。图廊只读 R30 的 Real 夹具结果，ETF 和平准基金关闭。未改变撮合、交易时段和费用等制度，也未使用交易者盈亏筛选结果。

- 图上画连续竞价 237 拍。每拍取末尾的买一、卖一，白点只在该分钟有成交时标示最后一笔价格。缺报价、午间休市均断线。各图价格与成交股数独立缩放。按分钟比较时可悬停、拖动、使用方向键或复制「当前分钟链接」。
- 价格原始单位为分，图上为元。双边俱全时，价差 bp 为两档差值除以中价再乘 10,000。申报取 `Submitted`，含当拍被拒的申报。成交按单边股数累计，账户内成交不会增加异户主买和主卖。双向要求同一分钟既有异户主动买入成交也有异户主动卖出成交。跨股 CV 按五股分别累计双向分钟，再取总体标准差除以均值，均值为零时无比值。
- 通过「详细分时与机构方向委托」查看开盘集合、连续竞价、收盘集合的 239 个显示时点，沿用 [R29 分时](../../r29/charts/README.md) 和 [R25 的逐笔归因](../../r25/charts/README.md)。日量用全部 255 拍累计，含两场集合竞价。主动成交腿见 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md)。
- 逐笔极值区可跳到某版实际出现最大跳价、最大跨档数和最大成交跨度的证券与分钟，展示首末两笔的主动单号及实成价量。分时图只标该分钟的末价。相邻成交跳价在同股同一半天内计算，允许中间有空白分钟。单笔跨档数取同一主动单实成的不同价位数量，跨度取首末价差绝对值除以首价。
- 按种子查看五股热图。冻结要求同一半天内连续至少 60 拍缺买一且无成交，触跌要求跌停价实成。全天零成交可发生在买卖一都齐全时，筛选框列出两版中任一版的 600101 零成交日。

## 典型日与单次复核

两档各版的 600101 都可在种子 503 第 11 日及种子 2001 第 24 日查看整天委托。过滤来源、买卖方向和终止原因，点连续竞价申报时点同步两幅分时。

- 申报时点展示订单到达撮合簿前的盘口。交易者决策时能看到的快照、同一拍前序委托处理后的盘口及拍末盘口可能各不相同。触价按实际到达前的对手价判断，集合竞价和被拒单不标主动。主动、被动和集合实成按原委托全生命周期加总，余股取终止时点。
- 高价主线种子 503 第 11 日，237 个连续竞价拍末都是 302.14 / 302.15 元。501 笔连续竞价申报中，498 笔在到达时面对一分价差，全日无成交。原价主线种子 2001 第 24 日有 236 个双边齐备拍末，216 个为一分价差，全天也无成交。
- 「单次复核」只重放高价主线种子 503 第 11 日的一个合格机会。第 20 拍 525 号账户撤回第 48 号计划 2,300 股旧卖单，下一拍以 302.14 元重新申报 1,700 股。该计划后续实成 285,607 股，全日成交 287,507 股，双向成交 0 分钟。展开列表可按时间查阅后续子单。整局方向子单复核实验早已走出不同历史，不能把两条路径的成交量相减当作该次撤单的贡献。
- 逐日重放表只列高价档 42 个主线零量日中有资格复核的 9 天。每个股票日独立从头重放，在当日首次符合条件时仅打开一次复核。原价档 4 个主线零量日均未出现合格机会，未构造单次干预轨迹。9 次重放都出现了交易，均为 0 个双向分钟。未命中的日期及两档其他零量日均不能据此推断能恢复成交。图廊没有验证真实 A 股逐笔分布。

## 复验

在本目录执行。使用已有 Python、Ruff、Node.js、Playwright 与 Chromium，无新增依赖。先完成本轮四组整局实验、逐笔统计、典型日和单次复核。每组需在根目录下提供 `arm-16`、`arm-17`、`arm-316`、`arm-317` 以及 `metrics-results`、`risk-results`、`tail`。附加输入包括 `stats-tmp/<组>/daily.csv`、`examples.csv`、`tape/<版本>/arm-<档位>/<种子>.csv`、`isolate/arm-16.csv`、`isolate/arm-316.csv` 和对应的单次重放目录。此处 `tape` 和 `isolate` 用 16、316 表示原价和高价，`base` 表示主线。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r30
export TMPDIR="$R/gallery-tmp" NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec '
  pids=()
  for f in inspect.js tape.js verify.cjs; do node --check "$f" & pids+=($!); done
  bash -n replay.sh & pids+=($!)
  for t in test_compare test_tape test_moments; do /usr/bin/python3 -B -m unittest "$t" & pids+=($!); done
  ruff check --no-cache . & pids+=($!)
  ruff format --check --no-cache . & pids+=($!)
  status=0
  for p in "${pids[@]}"; do wait "$p" || status=1; done
  exit "$status"
'
bash replay.sh detail value trend permute cross
bash replay.sh collect value trend permute cross
bash replay.sh index value trend permute cross
bash replay.sh verify value trend permute cross
```

前三项生成任务拒绝覆盖已有图廊及中间数据。重新生成应在 R30 缓存下另建空目录，并将上述输入按原相对路径链接进去。已有页面可只执行 `verify`，截图会更新。每组长验收共用文件锁，每个批次由独立的 294 秒进程树期限监督。分时、行情复算按 24 路处理，入口并发核对独立指标、典型委托、主线镜像及极值。浏览器在两页并行核对，每页 12 路解压，逐组遍历 108 局，核对所有股票日的图表数据、两个典型日的逐拍申报和实成、定位链接及宽窄屏交互。

## 补充分时

[打开补充页](/data2/home/baiyifan/.cache/stock_market_game/astra-r30/gallery/extra/index.html)。总览页顶部也有入口。选择实验、档位、种子、证券和日期，在两幅分时图上同步检查开盘集合、237 个连续竞价分钟和收盘集合。成交价和累计成交均价取自模拟成交，首笔发生前留空。勾选共用涨跌幅轴可按各自前收比较走势。下方 25 日色条分别标示两版全天零量、有成交但无双向分钟、至少有一个双向分钟。当前分钟链接可定位所选股票日和时点。

| 输入 | 原价对照 | 200 元档对照 | 比较的变化 |
| --- | --- | --- | --- |
| `edge` | 主线 | 主线 | 区间外的基本面评分使用最近端点 |
| `matched-edge` | 主线 | 估值同尺度 | 同上，原价复用 `edge` |
| `matched-trend` | 主线 | 估值同尺度 | 独立趋势偏好，原价复用 `trend` |
| `matched-permute` | 主线 | 估值同尺度 | 保持逆向人数再重排，原价复用 `permute` |
| `matched-cross` | 主线 | 估值同尺度 | 在途方向子单复核，原价复用 `cross` |
| `ask` | 主线 | 主线 | R29 折价卖一历史对照 |

对于 `matched-*`，独立汇总 CSV 的 `version=main` 表示该实验左臂，不能直接作为界面标签。打包时将高价左臂的日线和分钟文件与 `value/arm-317` 逐文件核对，原价左臂与 `base/arm-16` 核对。六组共用的路径按实际版本和价档去重。原价显示 6 个版本、高价显示 8 个版本，合计 378 个种子包、47,250 个股票日。该数量用于核对包的覆盖度。相同开局、重复使用的原价路径及行情相同的实验均不能作为独立样本重复计数。补充页没有逐单明细。

先按上节创建原图廊。补充脚本读取 `edge` 及四组 `matched-*` 下的四个 arm 和 `verified/{daily,market}.csv`，R29 则读取 `$R/../astra-r29/trial` 和 `$R/stats-tmp/ask/{daily,market}.csv`。复跑到另一个目录时要保留这些相对输入路径。按原图廊相同的 R、NODE_PATH、TMPDIR 环境执行。

```bash
timeout -k1 9 bash -ec '
  /usr/bin/python3 -B -m unittest test_extra & a=$!
  node --check extra.js & b=$!
  node --check verify_extra.cjs & c=$!
  bash -n extra.sh & d=$!
  wait "$a"; wait "$b"; wait "$c"; wait "$d"
'
bash extra.sh build
bash extra.sh publish
bash extra.sh verify
```

`build` 使用 [R20 的分时计算](../../r20/charts/gallery.py) 和 [R22 的压缩格式](../../r22/charts/charts.py)，24 路构建，并按六组独立核对逐日、分种子、分股和总体指标。`publish` 将补充目录移入原图廊，再向原入口添加一条链接，原入口备份为 `gallery-tmp/before-extra.html`，原四组数据包保持不动。已有页面仅需运行 `verify`。Chromium 使用三个页面并行，一页检查六组双价对照、窄屏交互和定位，另两页各 12 路解压并逐拍核对全部 47,250 个股票日。每个长批次共用文件锁并包含独立的 294 秒进程树期限。
