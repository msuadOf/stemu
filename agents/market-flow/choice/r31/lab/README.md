# R31 复现与证据边界

## 实验条件

基准 `c49cddcd5` 与本轮主线 `0ae9a8354` 的 packages/engine 一致。沿用 [R20 probe](../../r20/probe/probe.rs)，每局只有一个实验开关变化。种子取 7、13、89、503、2001、2004、2018，覆盖平静、冲板、下跌与缺买一案例。每局 25 日、5 股、500 户散户、6 户游资和 25 户机构。Real，ETF、平准基金和既有研究夹具的价格笼子关闭。没有引入做市商或强制成交。分钟拍、既有游戏前史与开局分配、简化交易规则均保留，不能据此校准真实 A 股逐笔频率。

- 16 以原价启动。316 延用 600610 从 7.55 元到 200 元的初价比例，股票初价和散户现金中位数同比例调整。与 R30 不同，[fixture.patch](fixture.patch) 在个人提取报表时统一换算年报货币字段、可比收入与中期增长输入，由每个人按原方法推算估值。金额按分，用 [scale.rs](scale.rs) 做有符号的就近取整。不放大股本、比率，不修改公司账簿，不覆盖不可用原因。不能再叠加 R30 的 matched.patch。
- [market.py](market.py) 跨价档核对个人已知年报身份与金额，按报告重新计算估值及上下沿、按观察价逐次复算基本面得分，再复用 R30 逐笔对账。原价 base 的日线、分钟、计划和逐笔 O/L 顺序与 R30 同种子一致。开局前史和成本并不逐人等比。例如种子 7 账户 58 首拍 300260 成本分别为 37.71 和 916.92 元，见 [开局分配](../../../../../packages/engine/src/session/initial_allocation.rs#L177)。一分最小单位也不缩放。单变量结论限于同价档的同种子配对。
- F31 按序保留受理、终止、实际执行，N31/K31/J31 记录到达和定价。按订单身份关联，不能把到达时盘口当作决策时盘口。W30/V30 是报告和评分，R31 是散户复核，HP31/H31/HO31/HR31 是游资观察与协调前意图，IC31 是在途复核。各角色指标和分母见子报告。
- 两套可执行共用相同记录。probe 的 base、guard、trend、review 分别为基准、仅改变耐心动机跨价保护、仅改变 ActiveTrader 五日解释抽样、仅改变机构在途复核。sole 在基准基础上附加独立分支的唯一自有买档判断。先构建 probe 后再装配 sole，避免候选混入对照。

## 复现命令

从研究树根运行。需要本地 R30 基线、独立候选提交、Rust 离线依赖和 Web 的 Playwright。使用全新输出目录。已有记录在缓存 astra-r31 下。图廊仅输出六对。Node 脚本是浏览器长验收。运行中应检查进程树。

```bash
set -euo pipefail
export H="$PWD/agents/market-flow/choice/r31"
cache=/data2/home/baiyifan/.cache/stock_market_game
root=$(mktemp -d "$cache/astra-r31/repeat-XXXXXXXX")
ln -s "$cache/astra-r30" "$root/astra-r30"
export R="$root/astra-r31"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir -p "$R"/{tmp,run,log}
git worktree add --detach "$R/probe" c49cddcd5
cd "$H/lab"
bash prepare.sh base
bash build.sh
for v in roster base guard trend review; do
    flock "$R/lock" timeout -k1 294 bash batch.sh "$v"
done
bash prepare.sh sole
bash build.sh sole
flock "$R/lock" timeout -k1 294 bash batch.sh sole
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B market.py "$R" "$R/results"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B -c 'import market as m,sys;m.VERSIONS=("base","sole");m.main(*map(m.Path,sys.argv[1:]))' "$R" "$R/sole-results"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B sole.py "$R" "$R/turns.csv"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B cards.py "$R" "$R/gallery"
export NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules
flock "$R/lock" timeout -k1 294 node browser.cjs "$R/gallery"
```

每轮 14 局并行，按组串行。cargo 使用 16 路和 engine 16 线程，链接时并行编译模拟与测试。基础表和 sole 的差异表分开保存，日表和原始日志只留缓存。配对表 less、same、more 表示指标相对基准减少、相同、增加的种子数，median 为逐种子差值中位数。所有比较均未用盈利筛选。

## 验收记录

- 财报换算和唯一买档分别先因缺失函数红灯，再通过 3、2 项 Rust 短测。散户、在途与趋势的红绿证据见子报告。两套探针分别 16 项通过。四个目录的 Python 短测并发，9 + 11 + 15 + 8 项通过。Ruff 检查通过。
- 在干净基准另装配一次，含 sole 的所有源文件差异与实验现场逐字节一致。首个临时检查脚本未保护多进程入口，修正后通过。此前预构建一个不存在的依赖包失败，改用实际 Cargo 清单构建成功。
- 独立候选首次原生测试编译到达 294 秒期限，复用已完成依赖后以相同期限和 16 路重跑，128 秒完成。engine 的 coordination、intraday_review_tests、hot 和 decision_tests 选中 63 项，16 线程全部通过，其余 3,949 项未运行。保留 5 条未用代码或注释警告。没有进行全仓回归。
- 六对日图逐拍回查主动方和股数。Chromium 并行验收 1380 与 390 像素视口，检查选择、同步、集合与午间时钟、零量、账户读数、外部请求及页面异常。未部署。
