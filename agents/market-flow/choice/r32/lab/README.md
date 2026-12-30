# R32 复验

## 方法和范围

实验以 R31 研究树 043cc68b5 为基础，packages/engine 与主线 0ae9a8354 一致。只在临时探针里依次装配同尺度夹具、keep、exit、hot 三份补丁。引擎编译一次，各局均使用同一可执行。配置由 [batch.sh](batch.sh) 显式设定，R31 的在途重评和趋势开关保持基线。review 的原价归因读取既有 14 份原始日志。未对生产代码、交易制度、公司账簿、Simple、ETF 或平准基金作修改。

[沿用 R31 夹具](../../r31/lab/README.md)，原价和高价分别以 600610 开局 7.55 元、200 元为参照，同时变换各股初价、散户现金中位数和本人估值所见的财报货币字段。独立复算报告、估值、基本面分数和分时。最小报价单位仍为一分，前史与开局成本无法逐户等比。Real 运行，五股、500 户散户、25 户机构、6 户游资。ETF 和平准基金关闭，保留既有夹具对价格笼子的简化。种子 7、13、89、503、2001、2004、2018 各运行 25 日。每版每档 875 个股票日，六版合计 10,500 个股票日，种子重复使用不能视为独立样本。分钟拍无法还原连续时间盘口，未作真实 A 股逐笔校准。

[compare.py](compare.py) 复用 R31 逐笔对账和分组，按成交主动方统计。R32 的 base、guard 双档均与 R31 同组核对日线、分时、计划、O/L 逐笔及交割顺序，原价 guard 与 base、combo 与 keep 也全部一致。为防极低股价把一分波动算成大跳，rates.csv 另列跳价中恰好一分的次数及扣除后的每千相邻成交对跳价次数。one_tick_per1000 为每千次双边报价中价差一分的次数，next_trade_per1000 是同半日仍有完整 15 拍窗口时，一分价差且本拍无成交的观察中随后 15 拍有成交的千分比。窗口可重叠。paired 表以各种子相对基线的增减方向和差值中位数描述异质性，interaction 为组合减 keep 再减 guard 加基线。[persistence.py](persistence.py) 统计连续收跌，平收或零量中断，after3 分母取此前至少三日连跌且能观测当天收盘的股票日，rebounds 计其中收涨日。down20 是 25 日内至少 20 日收跌的种子数。

## 运行

从研究树根用 Bash 运行，使用新的输出目录。需要本机已归档的 R30 和 R31 对照、离线编译依赖及 Playwright。复验各角色时在对应子目录执行报告的命令，将其中的 R 改成当前复验目录。每个长批次共享进程树期限，锁外排队，核对进程树并发。下列复验使用独立目录，避免覆盖原始记录。

```bash
set -euo pipefail
export H="$PWD/agents/market-flow/choice/r32"
cache=/data2/home/baiyifan/.cache/stock_market_game
root=$(mktemp -d "$cache/astra-r32/repeat-XXXXXXXX")
for n in 30 31; do ln -s "$cache/astra-r$n" "$root/astra-r$n"; done
export R="$root/astra-r32"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir -p "$R"/{tmp,run,log}
git worktree add --detach "$R/probe" c49cddcd5
cd "$H/lab"
bash prepare.sh
H="$H/../r31" bash "$H/../r31/lab/build.sh"
flock "$R/lock" timeout -k1 294 bash wave.sh roster
flock "$R/lock" timeout -k1 294 bash wave.sh base guard
flock "$R/lock" timeout -k1 294 bash wave.sh keep combo exit_noval ext_book
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B compare.py "$R" "$R/results"
timeout -k1 9 /usr/bin/python3 -B persistence.py "$R"
for f in ../results/*.csv; do cmp "$f" "$R/results/$(basename "$f")"; done
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B view.py "$R" "$R/gallery"
export NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules
flock "$R/lock" timeout -k1 100 node browser.cjs "$R/gallery"
```

## 检查记录

- 16 路 smoke 构建，engine 16 线程，64 个代码生成单元，保留 6 个已有警告。探针 16 项、提取自研究补丁的 Rust 10 项、五目录 Python 33 项均通过，Ruff 通过。没有运行全仓回归。实验判断函数、矩阵、交互、逐笔展示和趋势持续性均先跑失败用例再实现。子报告列出各自红绿范围。
- 首批拟同时跑 base、guard、keep，但 keep 输出目录与开发树重名，目录保护阻止写入。保留首批成功的 28 局，移走开发树，再并行跑另四组 56 局。原生探针每局独立进程，每组 14 路，第二批核实 56 进程。Python 首次合并发现测试时与 R30 同名模块冲突，改名后五目录并行通过。
- 用归档补丁在新树重装后与模拟现场的全部改动逐字节一致。分时图廊复核 18 个股票日的成交量、方向、价格及对手，离线 Chromium 在 1380 与 390 像素视口并行检查九对、时钟切换、同步、成交读数、页面错误与外部请求。图廊只发布到本机缓存。
