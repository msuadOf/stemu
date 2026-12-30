# R34 复验

研究归档基于 R33 的 1c3b331f7。探针按前序研究的相同底稿 c49cddcd5 装配，生产引擎文件没有进入本轮差异。固定 7、13、89、503、2001、2004、2018 七个种子，arm 16 为原价，316 为 R31 的价格、现金、财报按同尺度放大的夹具。分钟实验每交易日 255 拍，连续竞价 16–135 及 136–252。固定窗口不计集合成交，全天零量包含集合。策略复核只使用当时公开市场信息和本人状态，事后才按账户串联。

## 从干净工作树重建

以下从 nx/r34-src 仓库根运行，用于在尚无 astra-r34 结果的环境复建。需要相邻 astra-r30、astra-r32 和 astra-r33 的历史日志。目标目录已存在时第一条 mkdir 就会退出，不覆盖已有局。当前机器可直接使用下一节只读复验。

```bash
set -euo pipefail
export H="$PWD/agents/market-flow/choice/r34"
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r34
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir "$R"
mkdir "$R"/{log,run,tmp}
git worktree add --detach "$R/probe" c49cddcd5
bash "$H/lab/prepare.sh"
timeout -k1 9 bash "$H/lab/verify.sh"
timeout -k1 9 bash "$H/lab/check.sh"
H="$H/../r31" bash "$H/../r31/lab/build.sh"
bash "$H/lab/run.sh"
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/lab/compare.py" "$R" "$R/results"
flock "$R/lock" timeout -k1 30 /usr/bin/python3 -B "$H/lab/persistence.py" "$R"
flock "$R/lock" timeout -k1 100 /usr/bin/python3 -B "$H/lab/view.py" "$R" "$R/gallery"
NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules flock "$R/lock" timeout -k1 100 node "$H/lab/browser.cjs" "$R/gallery"
```

## 现有批次复验

```bash
set -euo pipefail
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r34
export H="$R/src/agents/market-flow/choice/r34"
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
timeout -k1 9 bash "$H/lab/check.sh"
flock "$R/lock" timeout -k1 294 bash "$H/lab/recheck.sh"
```

[check.sh](check.sh)并行运行 35 项 Python 和 13 项 Rust 短测。两版探针各自 16 项测试通过。首次构建使用 16 路 Cargo，engine 16 线程、64 个代码生成单元。全局锁下先跑 14 路名册，后续市场实验按 42、42、56、28、14 路分批。前十组在增加 reprice 模块前完成。最后两批使用新二进制，仅 retry 与 plain_retry 开启重估。重新运行时最后三组可并为 42 路。每批独立进程树期限 294 秒，整批之外不并发其他全量验收。verify.sh 在临时工作树重建最终装配，含新增文件的补丁与实跑树逐字节一致。

[compare.py](compare.py)用 14 路复核 182 局，原价 base 另与 R30 对账。combo 对 R32，base、keep、exit_fixed、ext_book、ext_exit 对 R33，共 84 局。比较日表、分时、计划、O、L、F31 和 X32。R33 后来合入 main 的风险例外修复对应 risk_only，在现有 14 局里另与本轮 base 逐笔一致。exit_guard 原价也与 exit_fixed 七局逐笔一致。这些验证限于指定样本，exit_fixed 仍是 R33 的实验条件，含无估值减仓新入口和旧版撤停，不代表当前 main。全套结果再复算一次，日表及汇总表逐字节相同。

[recheck.sh](recheck.sh)从原始回放并行复算四条研究线，逐个比较目录，再核对散户初选、重估、固定窗及六张市场表。图廊以 18 路从两侧实成重建九对分时，Chromium 同时检验 1380 与 390 像素宽度、换页、逐拍切换、午休前后、关键逐笔身份与价量、空成交线口径和无网络请求。单文件 362,621 字节。没有运行整个仓库的回归测试。

## 表和单位

- [batch.sh](batch.sh)列出每个开关。keep 保留初选意向并接受强反证，combo 另开 R31 相对让价预算。ext_book 从公开五档扣掉本人余量，ext_exit 另开统一期限复核。veto 和 memory 各自只对 keep，remember 和 exit_guard 各自只对 exit_fixed，personal 对 ext_exit。记忆事件 M34 分属互斥实验，不跨版本合并。
- [demand.py](demand.py)关联 G34、R31、F31。价格和金额均为分，数量为股。initial 是初选仓位差额，want 是复核后的意向，eligible 是可执行差额。candidate 是原被动试价，quote 是报价保护前的试价，limit 是个人限价。alternative_limit 只在 B 的 44 个原拟跨价快照上静态重算。不能把未申报的意愿当成订单。a_details 仅含最终买入意愿，b_details 含所有非零意愿。未填写的评分与数值零有别。
- [retry.py](retry.py)对高价 2018 两条重估路径核对首次 F31 差异、N31 送达价和真实余量。repriced 表的 day、tick 为日序和日内拍，first_fill、ended 是从首日开始的累计拍，零表示无对应事件。股票索引依次为 000812、002156、300260、600101、600610。F31 的 taker 字段固定记录买腿，主动方向另读 side。盘中可能部分成交后撤余。
- [windows.py](windows.py)按原窗口时间固定取样，核对分钟量与逐笔量。matched 中 traded 为实成拍数，buy、sell 为申报笔数，active_buy、active_sell 为主动实成笔数，retail_sell 仅计散户主动卖出实成笔数。一个主动单可产生多笔成交。
- market 为绝对量，paired 对 base，effects 对直接父组。rates 的 per1000 分母是同股同半日相邻实成对数，multi_cent_per1000 另排除仅跳一分的事件。scores 核对交易者当时已知报告和个人评分。persistence 的 after3 只统计已连跌至少三日且下一日仍在样本中的机会。
