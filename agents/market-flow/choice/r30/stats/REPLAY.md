# 双价逐笔复验

使用 [R30 探针与矩阵](../experiments/) 的 5 股 Real 输入。200 元特指 600610 的初价，600101 在这档开局为 296.69 元。金额、报价用分，数量用股。这里仅统计 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 的买卖腿与实际主动方向，无交易制度和策略改动。

## 实验名称

四个新候选用矩阵目录名作为表中版本名。分支选择用 [launch.sh](../experiments/launch.sh)，其余开关维持 main。R20 的 16、316 为左臂，17、317 为右臂。这里的编号是统计器读取的目录编号。R26 的 both、learn 分别对应左、右两组，沿用旧名。

| 版本 | 开关或历史输入 | 机制 |
|---|---|---|
| main | base | 生产基线 |
| ask | R29 trial 的 17、317 | R29 单边折价卖一对照 |
| value | R30_VALUE=matched | 高价档换算个人估值，覆盖机构、散户及依赖估值的保护价 |
| trend | R30_TREND=split | ActiveTrader 的五日趋势解读偏好与亏损反应分别抽样 |
| permute | R30_TREND=permute | 按 split 的抽样顺序重新分配每局主线原有的逆向人数 |
| cross | R30_CROSS=action | Normal 方向计划在符合条件时撤回排队子单，再次观察后重新判断 |

## 输入与命令

在本目录运行，结果要放在新的空目录。先完成各候选的 metrics 和 tail 汇总。历史 R29 折价卖一使用既有 trial。读取原始 .log 逐笔、.minute 截面和 .csv 日线。没有使用收益率或盈亏门槛。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r30
export TMPDIR="$R/stats-tmp"
mkdir -p "$TMPDIR"
out="$TMPDIR/recheck-$$"
mkdir "$out"
timeout -k1 9 bash -ec '
    /usr/bin/python3 -B -m unittest test_paths test_archive test_repair & a=$!
    /usr/bin/python3 -B -m unittest test_recount test_examples & b=$!
    ruff check --no-cache . & c=$!
    ruff format --check --no-cache . & d=$!
    wait "$a"
    wait "$b"
    wait "$c"
    wait "$d"
'
groups=(ask value trend cross permute)
for group in "${groups[@]}"; do
    source="$R/$group"
    if [[ $group == ask ]]; then source="$R/../astra-r29/trial"; fi
    echo "24 路逐笔与分时复核 $group"
    flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B recount.py "$source" "$out/$group" "$group"
    timeout -k1 9 /usr/bin/python3 -B examples.py "$R" "$out/$group"
done
timeout -k1 9 /usr/bin/python3 -B archive.py "$out" "$out/all" "${groups[@]}"
timeout -k1 9 /usr/bin/python3 -B repair.py "$out" "$out/all" "${groups[@]}"
timeout -k1 9 /usr/bin/python3 -B examples.py "$R" "$out/all"
for table in "$out"/all/*.csv; do cmp "$table" "results/$(basename "$table")"; done
cmp "$out/ask/idle.csv" ../../r29/metrics/results/idle.csv
```

汇总时 6 路核对各表，其中包含主线的表逐行比较主线记录，5 路按原零成交日复查恢复情况，12 路按极端值定位原始委托。

对单独的匹配对照批次，若左臂换成新的高价估值口径，应在该批次目录运行统计，并将 examples.py 的 `--reference` 设为含对照 arm-316 的目录名。分时表中 main 此时仅表示该批次的左臂。匹配对照数据不混入这里的主线表。

## 口径与边界

每组两档各 27 个种子，每个种子每股 25 个股票日。连续竞价取第 16 至 252 拍，每日 237 分钟。第 136 拍重新计算半日内连续长度。不用没有成交的分钟补价格。

- 对每股每拍用 O 的实成重建末价、成交量、金额、同户成交和异户主动买卖股数，与分钟表对齐。逐日核对成交量及上下限价上的实际成交量。分代码和种子汇总后核对 R20 的成交、触板和 CV。缺档与恢复沿用 [R26](../../r26/tail/REPLAY.md) 的 book 并核对其分组表。连续竞价双向实成要求有异户主动买也有异户主动卖。在满足双向的分钟中，one_owner 表示本拍全部主动方均为同一人，two_owners 表示至少两名主动方。own 是同一账户同时为买卖双方的成交股数，含集合竞价，与 one_owner 的含义不同。
- 推断扫盘使用连续竞价实际主动腿对应的单号，同一交易日同股按单号合并，排除同户成交。若当拍余量又被别人打到，只计前段主动成交。active 是至少一笔主动实成的委托数，B 与 S 为主动买卖，T、P、R、H 分别为机构做 T、方向计划、散户、游资。sweeps 指一单主动成交在至少两个不同实成价位，sweep_qty 为这些单的全部主动实成股数。同一价位的多笔成交只算一档。sweep5 与 sweep100 分别要求至少五个实成价位、首末实成价差的绝对值至少为首价的 100 bp。sweeps_pct、sweep5_pct、sweep100_pct 分母均为 active。levels_max 和 spread_max_bp 是最大实成档数和该价格跨度的最大值，无法反映未成交或已撤销的盘口深度。
- pairs 在同一只股票同一半日内取连续两笔异户实成，既含同拍，也含中间多分钟没有成交的情形。jump100 计数条件为 10,000 × |后一笔成交价 − 前一笔成交价| ≥ 100 × 前一笔成交价。jump100_pct 是 jump100 除以 pairs 再乘 100。按日、种子或价档汇总时先分别累加分子与分母，不跨午休、交易日和证券配对。jump_max_bp 为最大绝对跳价。100 bp 与五档是观察尾部的统一口径，没有作为策略阈值。
- silent60 只要求同一半日连续至少 60 拍无成交。quoted60 还要求期间每拍末双边齐全，penny60 再要求每拍均只差一分钱。frozen60 则要求这段静默期间每拍末缺买一。均按股票日计，某日可以在不同时段满足多个条件。no_trade 是连开收盘集合也无成交的股票日。one_windows 只选拍末价差一分钱、拍内无成交、且同半日剩余至少 15 拍的分钟。one_trade1 和 one_trade15 表示随后 1 或 15 拍有成交。重叠窗口按分钟加权，不能当作独立实验，亦不能据此判断某笔申报是否愿意吃掉当时的卖一。
- starts15 从同半日开始或有买一转为无买一且有卖一的拍末算起，要求随后至少 15 拍且观察窗口不重叠。rebid15 为随后 15 拍出现过买一，stalled15 为随后既无买一也没有成交。各组窗口数量和进入原因不同。比例以对应窗口、委托或相邻成交数作分母，分母为零时留空。
- market 表含总量、逐股和逐种子市场与 600101。paired 正数代表候选较主线增加，without_max 与 without_min 为剔除单个最大、最小变动种子后的净变化，仅用于敏感性复核。transitions 的 added、cleared、kept 对应同一种子同股同日新增、消失、保留的条件。peaks 对并列的最大值按固定种子、日期和证券顺序选首例。idle 只列全日零成交记录，字段兼容 [R29](../../r29/metrics/REPLAY.md)，申报笔数不等于入簿笔数。全量 daily 表仅留本地缓存。
- recovery 的六种状态仅对主线全天零成交的相同种子、股票与日期分类。zero 表示仍然没有成交，call 表示仅集合有成交，buy 与 sell 表示连续竞价只有一种主动方向。both 表示两种主动方向均出现，但时间错开。two 表示至少一分钟出现双向实成。这些窗口不含候选新出现的零成交日，需与 transitions 表结合查看。longest 和最后三列覆盖各自版本全部 25 个交易日，给出最长连续零成交交易日数及一个达到该长度的例子。
- outcomes 对每个主线零成交股票日保留每个版本在相同种子、证券、日期和价档的 result 及成交分解。result 和 recovery 使用相同的六种状态。qty 包含集合成交量，active_buy、active_sell 仅含连续竞价异户主动实成股数，two 仍以分钟计。
- examples 按 peaks 的全市场极值，从逐笔原表再次校验并导出事件及委托号。first_tick 与 last_tick 为日内拍号，首末价格用分，数量用股。跳价两端可能来自不同主动单，因此不填 active_qty。其余两类事件的 active_qty 是该单的全部异户主动成交股数。
