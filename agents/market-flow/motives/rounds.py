"""从无玩家的分钟 trace 统计同账户反向成交和同类账户的申报分歧。"""
from collections import Counter, defaultdict, deque
from concurrent.futures import ProcessPoolExecutor
import csv
import json
import sys


KINDS = ("Institution", "Retail", "Hot")
COUNTS = ("buy sell self_qty dip_buy same same_higher dip_same_higher "
          "later later_higher dip_later_higher order_ticks opposed_ticks").split()


def category(motive):
    if motive == "InstitutionIntraday":
        return "Institution"
    if isinstance(motive, dict) and len(motive) == 1:
        key = next(iter(motive))
        if key == "InstitutionPlan":
            return "Institution"
        if key in ("Retail", "Hot"):
            return key
    raise ValueError(f"未支持的动机 {motive}")


def consume(queue, day, tick, qty, price, counts):
    # 只配对较早 tick，卖价不高于买价也必须扣除配对量。
    while queue and qty:
        d, t, remaining, cost, dip = queue[0]
        if day - d > 3:
            queue.popleft()
            continue
        if (d, t) == (day, tick):
            break
        matched = min(qty, remaining)
        span = "same" if d == day else "later"
        counts[span] += matched
        if price > cost:
            counts[span + "_higher"] += matched
            if dip:
                counts["dip_" + span + "_higher"] += matched
        qty -= matched
        if matched == remaining:
            queue.popleft()
        else:
            queue[0] = d, t, remaining - matched, cost, dip


def analyze(rows):
    rows = iter(rows)
    header = next(rows)
    if (header["type"] != "start" or header["version"] != 1
            or header["ticks_per_minute"] != 1 or header["days"] <= 0):
        raise ValueError("仅支持第 1 版每分钟 1 tick 的完整 trace")
    codes = header["codes"]
    if not codes or len(set(codes)) != len(codes):
        raise ValueError("证券列表为空或重复")
    totals = {(code, k): Counter() for code in codes for k in KINDS}
    queues = defaultdict(deque)
    intents = defaultdict(lambda: (set(), set()))
    date = None
    day = 0
    for row in rows:
        event = row["type"]
        if row["seed"] != header["seed"]:
            raise ValueError("seed 不一致")
        if event == "end":
            if day != header["days"] or any(ticks[c] != 255 for c in codes):
                raise ValueError("日结记录不完整")
            if next(rows, None) is not None:
                raise ValueError("结束后仍有记录")
            break
        if row["date"] != date:
            if date and (row["date"] <= date or any(ticks[c] != 255 for c in codes)):
                raise ValueError(f"日期乱序或日结不完整 {date}")
            date, day = row["date"], day + 1
            ticks, volume = Counter(), Counter()
            orders, prev = {}, {}
        code, tick = row["code"], row["tick"]
        if code not in codes or ticks[code] == 255 or tick != ticks[code] + 1:
            raise ValueError(f"未知证券或 tick 不连续 {date} {code} {tick}")
        if event == "order":
            order = row["fact"]["kind"]["Submitted"]
            key = code, order["order"]
            owner, side = int(order["account"]), order["side"]
            qty, kind = int(order["qty"]), category(order["motive"])
            if key in orders or qty <= 0 or side not in ("Buy", "Sell"):
                raise ValueError(f"重复或非法委托 {key}")
            orders[key] = owner, side, qty, kind
            if row["phase"] == "Continuous":
                intents[code, kind][side == "Sell"].add(owner)
        elif event == "trade":
            qty, price = row["qty"], row["price_cents"]
            if qty <= 0 or price <= 0 or code not in prev:
                raise ValueError(f"非法成交或缺少昨收 {code} {date}")
            volume[code] += qty
            for side, who in (("Buy", "buyer"), ("Sell", "seller")):
                key = code, row[side.lower() + "_order"]
                owner, direction, remaining, kind = orders[key]
                if owner != row[who] or side != direction or remaining < qty:
                    raise ValueError(f"成交与申报不匹配 {key}")
                orders[key] = owner, side, remaining - qty, kind
                counts = totals[code, kind]
                if row["buyer"] == row["seller"]:
                    if side == "Buy":
                        counts["self_qty"] += qty
                    continue
                counts[side.lower()] += qty
                queue = queues[code, kind, owner]
                if side == "Buy":
                    dip = price < prev[code]
                    if dip:
                        counts["dip_buy"] += qty
                    queue.append((day, tick, qty, price, dip))
                else:
                    consume(queue, day, tick, qty, price, counts)
        elif event == "tick":
            ticks[code] = tick
            if tick == 1:
                prev[code] = row["last_cents"]
            if row["day_end"] != (tick == 255) or (tick == 255 and row["bar"]["volume"] != volume[code]):
                raise ValueError(f"日结或成交量不符 {code} {date}")
            for k in KINDS:
                if (code, k) in intents:
                    buys, sells = intents.pop((code, k))
                    totals[code, k]["order_ticks"] += 1
                    if buys - sells and sells - buys:
                        totals[code, k]["opposed_ticks"] += 1
        elif event not in ("quote", "cancel"):
            raise ValueError(f"未知事件 {event}")
    else:
        raise ValueError("缺少结束记录")
    return [dict(seed=header["seed"], code=code, kind=k,
                 **{field: counts[field] for field in COUNTS})
            for (code, k), counts in sorted(totals.items())]


def replay(path):
    with open(path, encoding="utf-8") as trace:
        return analyze(map(json.loads, trace))


if __name__ == "__main__":
    paths = sys.argv[1:]
    if not paths:
        sys.exit("用法：python3 rounds.py 文件.jsonl ...")
    with ProcessPoolExecutor(max_workers=min(8, len(paths))) as pool:
        groups = list(pool.map(replay, paths))
    if len({g[0]["seed"] for g in groups}) != len(groups):
        sys.exit("seed 重复")
    writer = csv.DictWriter(sys.stdout, fieldnames=["seed", "code", "kind", *COUNTS],
                            lineterminator="\n")
    writer.writeheader()
    for group in groups:
        writer.writerows(group)
