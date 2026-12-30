# 低吸后首次复核

按 [ADR-0042](../../../../../docs/decisions/0042-trade-maker-taker-leg-semantics.md) 和 R36 的 [review.py](../../r36/wait/review.py) 口径，先从 F31 的 Submitted 取 DipBuyer 因 PositionRisk 申报的买单，再要求其为 Execution 买腿且主动方向为 Buy。集合竞价、仅申报、被动成交均不计。多笔扫档按同一户、同股、同日同拍计一次 bought。

从主动买成的下一拍起，只看本户同股最早一条连续竞价 R31。若同日且相差不超过 15 拍，计入 reviewed。跨午休仍按交易拍相减，lunch 和 lunch_reversed 另列其中跨越 135/136 拍的复核和转卖。跨日不续计。没有复核的买入从比例分母中排除。

- added 和 reversed 依据最终理由仍为 PositionRisk 且目标股数变化分别为正和负。reverse_pct 为 100 × reversed / reviewed，汇总先加总分子分母。其余结果计 other，包括保持、理由变化及 T1Locked。locked 只数后者中的卖出目标，无法据此确认此前的判断理由。
- eligible 是 reversed 中可执行卖出股数大于零的人次。sent 有新委托意图，submitted 有同拍同股 F31 卖单实报（包含随后被拒的申报），filled 有该批卖单至少一笔当日实成，含收盘集合竞价。每层都按人股拍计数，后续撤单再报不归入原单。T+1 下当天可卖的来自已有底仓，不能据此说当天买入的股份又卖掉了。
- 统计脚本分析研究日志，未修改交易制度、行为策略、存档或引擎。原始日志完整性由同批市场和订单核对保障。

## 复验

在本目录执行。两次复算均各 14 路并行。新组的完整清单见上级实验脚本，此处只列六个主组。

```bash
set -euo pipefail
export R=/data2/home/baiyifan/.cache/stock_market_game/astra-r37
export TMPDIR="$R/tmp"
temp=$(mktemp -d "$TMPDIR/follow-XXXXXXXX")
timeout -k1 9 /usr/bin/python3 -B -m unittest
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B follow.py "$R/../astra-r36" "$temp/old" cage_wide10 wait_adapt --legacy
flock "$R/lock" timeout -k1 294 /usr/bin/python3 -B follow.py "$R" "$temp/new" base cage_wide10 wait_budget intent_hold tech_div combo
```

## 旧组复核

两组双价共 28 局的 bought、added、reversed、other、sent 五列均逐种子与 [R36 归档](../../r36/wait/results/review/seeds.csv) 完全相同。10 项独立短测通过。未运行全仓回归。

[旧组复算](legacy.csv)中高价 cage_wide10 的卖出目标为 409/1,672，其中实报 399 次、当日实成 144 次。wait_adapt 为 503/2,074，其中实报 455 次、当日实成 166 次。跨午休的复核分别有 40 和 49 次，两组各有 14 次反手。若排除跨午休，反手比例分别为 395/1,632 和 489/2,025。两组旧样本仅作口径校验。
