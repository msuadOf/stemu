"""按 Submitted 关联买卖双方，仅处理经过日内分析器校验的无玩家 trace。"""
from collections import Counter, defaultdict
import csv
import json
import sys


def reason(motive):
    if motive == "InstitutionIntraday":
        return motive
    if "Retail" in motive:
        return "Retail." + motive["Retail"]["reason"]
    if "Hot" in motive:
        return "Hot." + motive["Hot"]["style"]
    score = motive["InstitutionPlan"]["opinion"]["signal_score_bp"]
    return "InstitutionPlan." + ("negative" if score < 0 else "positive" if score > 0 else "zero")


def summarize(rows):
    rows = iter(rows)
    header = next(rows)
    if header["type"] != "start" or header["version"] != 1 or not header["codes"]:
        raise ValueError("需要日内 trace 第 1 版")
    orders = {}
    totals = defaultdict(Counter)
    closed = set()
    volume = Counter()
    for row in rows:
        if row["seed"] != header["seed"]:
            raise ValueError("seed 不一致")
        kind = row["type"]
        if kind == "end":
            if next(rows, None) is not None:
                raise ValueError("结束后仍有记录")
            break
        code = row["code"]
        day = (row["date"], code)
        if code not in header["codes"] or day in closed:
            raise ValueError(f"未声明的证券或已过日结 {day}")
        if kind == "order":
            order = row["fact"]["kind"]["Submitted"]
            key = day, order["order"]
            if key in orders:
                raise ValueError(f"重复申报 {key}")
            orders[key] = order, int(order["qty"])
        elif kind == "trade":
            qty = row["qty"]
            if qty <= 0 or row["side"] not in ("Buy", "Sell", None):
                raise ValueError(f"成交数量或方向异常 {day}")
            for side, owner in (("Sell", "seller"), ("Buy", "buyer")):
                key = day, row[side.lower() + "_order"]
                order, remaining = orders[key]
                if order["side"] != side or int(order["account"]) != row[owner] or remaining < qty:
                    raise ValueError(f"成交与委托不匹配 {key}")
                orders[key] = order, remaining - qty
                stats = totals[code, side, reason(order["motive"])]
                stats["qty"] += qty
                stats["trades"] += 1
                stats["first_trades"] += int(volume[day] == 0)
                stats["active_qty"] += qty if row["side"] == side else 0
            volume[day] += qty
        elif kind == "tick" and row["day_end"]:
            if row["bar"]["volume"] != volume[day]:
                raise ValueError(f"日 K 与逐笔成交量不符 {day}")
            closed.add(day)
        elif kind not in ("tick", "quote", "cancel"):
            raise ValueError(f"未知记录 {kind}")
    else:
        raise ValueError("缺少结束记录")
    dates = {date for date, _ in closed}
    if len(dates) != header["days"] or len(closed) != len(dates) * len(header["codes"]):
        raise ValueError("日结记录不完整")
    for (code, side, motive), stats in sorted(totals.items()):
        yield dict(seed=header["seed"], code=code, side=side, motive=motive, **stats)


if __name__ == "__main__":
    writer = csv.DictWriter(sys.stdout, fieldnames="seed code side motive qty trades first_trades active_qty".split(),
                            lineterminator="\n")
    result = list(summarize(map(json.loads, sys.stdin)))
    writer.writeheader()
    writer.writerows(result)
