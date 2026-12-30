# 正常上涨与震荡窗口的复核口径

本次只读 Real 连续局的日线、分时、成交、委托和交割。以 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 和 [R20 逐笔来源](../../r20/probe/origin.rs) 为准，复用 [R26 分时与交割核验](../../r26/tail/tail.py)。这些分类不进入交易者决策，不改变申报、撮合、涨跌幅或 T+1。

## 先固定样本，再比较候选

每条实验线各有原价、200 元两组。每组在同种子、同股票、同交易日配对。base 的 control 为 R25 组合，learn 的 control 为 R26 退出学习，budget 在各自对照上仅更换低吸规模计算。两条线的筛选基准不同。分组阈值是研究假设，按整分价格交叉相乘比较，边界不先舍入。

- rise 为正常上涨，日收盘相对昨收涨幅大于 0.5% 且不超过 3%。
- range 为窄幅收盘的震荡代理，绝对涨跌幅不超过 0.5%，且最高成交价高于最低成交价。这个简化条件允许盘中冲高回落，也可能含单向缓慢移动。它不保证来回震荡。
- positive 放宽至所有涨幅大于零且不超过 3% 的交易日，用于核查高价组正常上涨样本少时的敏感性。它和前两类有重叠，不能相加。
- 三种分类均要求当天真实成交，且全天没有涨停或跌停价成交。all 为未筛选的 25 日全量。

主窗口 previous 以对照前日类型选定次日，不用候选路径或当天结果筛选。首日无前序，末日无法再跟踪次日，故每档最多 3,240 对。same 固定对照当天类型，观察同一股票日在实验中的演化。这两个窗口都保留候选随后触跌、缺买一或全天没有成交的样本。common 要求两版当天均属该类，只用来检查仍处于相似行情的子样本。它会排除候选状态改变的股票日。上述窗口共用样本，无法把前期资产路径和当天直接影响分开。

## 指标和表

- groups.csv 汇总各窗口。days 为股票日数，qty 为全股单边实际成交股数。two 指连续竞价中同一分钟内同时有异户主动买与主动卖成交，zero 为该时段零成交分钟，no_trade 为全天零成交股票日，touch 为跌停价有成交的股票日。missing_bid 为缺买一的连续竞价分钟末个数，bid60 和 frozen60 分别为同一半日至少连续 60 个分钟末没有买一、同时没有买一和成交的股票日数。拍末截面无法说明拍内是否有报价。
- buy 与 sell 统计机构做 T 的买腿和卖腿，覆盖低吸、窄幅报价和高抛。orders 是受理笔数，qty 为受理股数，filled 为实际成交股数，active、passive 和 auction 分别是主动、被动与集合竞价成交股数，dry 为该侧没有实成的股票日数。集合竞价没有主动方向。同笔成交可能两腿都源于做 T，禁止把两腿相加视为全股成交。做 T 买入不代表当天可以卖出该批股份。
- 按交易日、股票、账户、方向和受理拍核对逐笔成交不超过受理量。探针生成时以委托号验证归属。按双方成交及交割核对每户每日量价，再复核做 T 买腿与逐股逐日汇总一致。成交时间晚于受理时，沿用原委托动机。
- seeds.csv 为逐种子同口径明细。pairs.csv 的 less、same、more、missing 分别为候选相对对照减少、不变、增加和该种子没有入选日的个数。examples.csv 是每个窗口缺买一时长增加最多和减少最多的配对样本，极值只用于定位。平手取种子、股票、交易日顺序首个。汇总股数可能由高成交股票主导，需和逐种子计数一起看。

## 运行

本目录用 Bash 执行，输入为各组下 arm-16、arm-17、arm-316、arm-317 的 27 份 csv、minute 和 log。需新的输出目录。长验收按组各用 24 进程核对 108 局。

```bash
set -eu
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r27
export TMPDIR="$R/normal-tmp"
mkdir -p "$TMPDIR"
timeout -k1 9 bash -ec 'python3 -B -m unittest test_normal test_anchor & a=$!; ruff check --no-cache . & b=$!; wait "$a"; wait "$b"'
for group in base learn; do
    flock "$R/lock" timeout -k1 294 python3 -B normal.py "$R/$group" "$R/normal-$group"
done
```

## 低吸数额变化的局部复算

anchor.csv 只做前序分组。对候选路径的每条 9 列 Z 低吸记录，先核对 J27 中 25 户 × 5 股的开局数量。固定同一拍的买入强度和现金上限，分别按当前持股和开局持股乘以原有比例，沿用该夹具的 100 股整手、最低一手及原有现金上限。held_qty 和 opening_qty 是这两种计算的合计股数。down、same、up 是开局方式比当前持股方式缩小、不变和放大的次数，removed 与 added 是对应股数的绝对差各自加总。

这些记录发生在退出能力学习及委托受理之前，不能与实际受理股数直接等同。固定开局数量会限制积累仓位后的放大，也会在减仓之后相对抬高买量。该复算只能说明相同局部状态下两种基数的区别，不能替代从开局分别模拟的对照。

## 冻结前的状态和稳健性检查

在 base 组的缺档极值样本中发现，即使前一日收盘价波动很小，盘口也可能已经长时间缺买一。保留原分组，另以 liquid.csv 做事后敏感性检查。仅在 previous 基础上要求对照前日缺买一少于 60 个分钟末且双向成交至少 1 分钟，仍然不以候选或后续行情筛选。这两条是分析筛选条件，不代表真实市场对正常交易日的定义。

可用以下命令核对高价种子 2001 的 002156 路径。按交易日分别输出收盘（分）、全股成交股数、缺买一时间、做 T 买入实成股数、全部来源受理的买单股数、候选路径到达低吸定量分支的次数及两种基数的局部股数。旧对照没有 Z 决策记录，后三列不适用。

```bash
timeout -k1 9 python3 -B - <<'PY'
import os
from normal import Counter, Path, ProcessPoolExecutor, csv, load

def day_summary(arm):
    root = Path(os.environ["R"]) / "base"
    stem = root / f"arm-{arm}/2001"
    orders = Counter()
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("O,"):
                v = line.strip().split(",")
                if v[3:5] == ["1", "N"] and v[6] == "B":
                    orders[int(v[1])] += int(v[7])
    with stem.with_suffix(".csv").open() as f:
        bars = [r for r in csv.DictReader(f) if r["code"] == "002156"]
    rows = load((root, arm, 2001))[1][2]
    for d in range(17, 26):
        r = rows["002156", d]
        extra = [r[k] for k in ("observations","held_qty","opening_qty")] if arm == 317 else []
        print(arm, d, bars[d-1]["close"], r["qty"], r["missing_bid"], r["buy_filled"], orders[d], *extra)

with ProcessPoolExecutor(2) as pool:
    list(pool.map(day_summary, [316, 317]))
PY
```
