# R33 复验

研究工作树使用 `nx/r33-src`。原始输出放在独立的 R33 缓存。以下为全新目录的复现方式，已有运行目录不能覆盖。需要同一缓存父目录下 R30、R32 已存的原价基准、四组双价回放与组合冻结原始文件。R33 的 engine 研究改动按层保存在补丁中。生产候选不依赖这套装配。

```bash
set -euo pipefail
export H="$PWD/agents/market-flow/choice/r33"
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r33
export TMPDIR="$R/tmp" CARGO_TARGET_DIR="$R/target"
mkdir -p "$R"/{log,run,tmp}
git worktree add --detach "$R/probe" c49cddcd5
bash "$H/lab/prepare.sh"
timeout -k1 9 bash "$H/lab/check.sh"
H="$H/../r31" bash "$H/../r31/lab/build.sh"
flock "$R/lock" timeout -k1 294 bash "$H/lab/wave.sh" roster
flock "$R/lock" timeout -k1 294 bash "$H/lab/wave.sh" base keep keep_review ext_book
flock "$R/lock" timeout -k1 294 bash "$H/lab/wave.sh" exit_noval trim_step stale_plan exit_fixed ext_exit
flock "$R/lock" timeout -k1 294 bash "$H/lab/wave.sh" withdraw_only withdraw_stress
flock "$R/lock" timeout -k1 294 bash "$H/lab/wave.sh" risk_only risk_stress
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B "$H/lab/compare.py" "$R" "$R/results"
flock "$R/lock" timeout -k1 30 /usr/bin/python3 -B "$H/lab/persistence.py" "$R"
flock "$R/lock" timeout -k1 100 /usr/bin/python3 -B "$H/lab/view.py" "$R" "$R/gallery"
NODE_PATH=/data1/baiyifan/workplace/stock_market_game/apps/web/node_modules flock "$R/lock" timeout -k1 100 node "$H/lab/browser.cjs" "$R/gallery"
```

构建复用 R31 的 16 路脚本，批次按 14 局一组并发。每批全局互斥，进程树期限 294 秒。对照按改动先后分批完成，最后两个增量补丁的开关只在值为 2、3 时启用。前九组用第一版探针，后两对分别用加上 withdraw.patch、再加上 risk.patch 的探针。各版均跑过 16 项探针测试。最终装配用 verify.sh 在临时树重建，对全量补丁含新增模块逐字节比对。check.sh 并行执行 23 项 Python 和 13 项 Rust 短测。各角色逐笔验证见相邻目录说明。

## 个人委托余量

[projection.patch](projection.patch) 撤去 R32 给 StockPublic 增加的内部字段及构造改动。公共买卖五档维持原样。协调层在同轮按股票和委托号关联 Submitted 与 Accepted，核对身份、方向及数量，只将申报量随受理发往本人组。受理时的挂出量已扣除先前主动实成，若再次扣所有成交会少算。因此从原始申报量逐笔扣 Fill，终结移除，组内增删记录撤销日志。初始化旧单只知道装入时间。立即全成从未挂出，无待复核余单。真实队前量不可从五档推出。

有四组共 56 局用 R32 历史逐笔校验，另校验 X32 外部承接、F31 申报至终结流水，未改动 public API 的外部构造例 publication_bench.rs 也通过 rustc 元数据编译。研究投影不是新公共协议。临时自救记忆还未接入回滚与存档，整套探针不作生产交付。

## 口径

market.csv 里 arm 16 为原价，316 按 R31 同尺度夹具联动价格、现金和公司财报。two 为同分钟内主动买、主动卖都有成交。both 是双边有价拍，one 为一分价差拍。frozen60 为同一半日至少连续 60 拍无买一且无成交的股票日。no_trade 包含集合。jump100 统计同半日同股相邻连续竞价实成变动至少 100 bp，rates.csv 同时列出剔除一分钱跳价的结果。effects.csv 是对直接父组的差和七种子增减数，paired.csv 统一对 base。persistence.csv 的 after3 只计已有连续至少三个收跌日且次日仍在样本内的机会，rebounds 仅计后一天收涨。各版本开局同种子，出现首个不同决策后不把后续委托号当成同一委托，不把相关性当作因果。
