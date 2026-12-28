"""从分钟日志还原实际成交时的委托动机及同一账户随后三日内的反向成交。"""
from collections import Counter, defaultdict, deque
from concurrent.futures import ProcessPoolExecutor
import csv
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "motives"))
import rounds


def origin(motive):
    kind = rounds.category(motive)
    if kind == "Retail":
        return "Retail." + motive["Retail"]["reason"]
    if kind == "Hot":
        return "Hot." + motive["Hot"]["style"]
    if motive == "InstitutionIntraday":
        return motive
    opinion = motive["InstitutionPlan"]["opinion"]
    score = opinion["signal_score_bp"]
    direction = "positive" if score > 0 else "negative" if score < 0 else "neutral"
    return f'InstitutionPlan.{opinion["source"]}.{direction}'


def analyze(rows):
    iterator = iter(rows)
    header = next(iterator)
    streak = Counter()
    orders, reference = {}, {}
    queues = defaultdict(deque)
    flow, pairs = defaultdict(Counter), defaultdict(Counter)

    def tracked():
        # 复用逐拍、双边订单账户和剩余数量、日成交量及结束标记校验。
        yield header
        day, date = 0, None
        for row in iterator:
            yield row
            event = row["type"]
            if event == "end":
                continue
            if row["date"] != date:
                day, date = day+1, row["date"]
                orders.clear()
                reference.clear()
            code, tick = row["code"], row["tick"]
            if event == "tick":
                if tick == 1:
                    reference[code] = row["last_cents"]
                if row["day_end"]:
                    bar = row["bar"]
                    down = bar["volume"] and bar["close"] < reference[code]
                    streak[code] = streak[code]+1 if down else 0
            elif event == "order":
                order = row["fact"]["kind"]["Submitted"]
                orders[code, order["order"]] = origin(order["motive"])
            elif event == "trade" and row["buyer"] != row["seller"]:
                qty, price = row["qty"], row["price_cents"]
                if row["side"] not in ("Buy", "Sell", None):
                    raise ValueError("主动方向无效")
                buy = orders[code, row["buy_order"]]
                sell = orders[code, row["sell_order"]]
                window = int(streak[code] >= 5)
                key = (code, window, buy)
                seller = flow[code, window, sell]
                seller["sell"] += qty
                seller["active_sell"] += qty if row["side"] == "Sell" else 0
                flow[key]["buy"] += qty
                flow[key]["active_buy"] += qty if row["side"] == "Buy" else 0
                flow[key]["dip"] += qty if price < reference[code] else 0
                queues[code, row["buyer"]].append((day, tick, qty, price, key))

                # 未见开局库存批次，按账户和证券配对观察。亏损卖出也消耗配对量。
                queue = queues[code, row["seller"]]
                while queue and qty:
                    d, t, available, cost, entry = queue[0]
                    if day-d > 3:
                        flow[entry]["unpaired"] += available
                        queue.popleft()
                        continue
                    if (d, t) == (day, tick):
                        break
                    matched = min(qty, available)
                    bucket = pairs[(*entry, sell)]
                    span = "same" if day == d else "later"
                    bucket[span] += matched
                    if price > cost:
                        bucket[span + "_higher"] += matched
                    qty -= matched
                    queue.popleft()
                    if matched < available:
                        queue.appendleft((d, t, available-matched, cost, entry))

    rounds.analyze(tracked())
    for queue in queues.values():
        for d, _, available, _, entry in queue:
            flow[entry]["unpaired" if header["days"]-d >= 3 else "censored"] += available

    def table(data, keys, fields):
        return [dict(seed=header["seed"], **dict(zip(keys.split(), key, strict=True)),
                     **{field: value[field] for field in fields.split()})
                for key, value in sorted(data.items())]
    return (table(flow, "code after_five origin", "buy sell active_buy active_sell dip unpaired censored"),
            table(pairs, "code after_five buy_origin sell_origin", "same same_higher later later_higher"))


def replay(path):
    with open(path, encoding="utf8") as source:
        rows = map(json.loads, source)
        first = next(rows)
        from itertools import chain
        return first["seed"], analyze(chain([first], rows))


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit("用法：python3 memory.py 输出目录 分钟日志.jsonl ...")
    directory = Path(sys.argv[1])
    with ProcessPoolExecutor(max_workers=min(8, len(sys.argv)-2)) as pool:
        results = list(pool.map(replay, sys.argv[2:]))
    if len({seed for seed, _ in results}) != len(results):
        raise ValueError("重复种子")
    for i, name in enumerate(("flows", "exits")):
        records = [row for _, tables in sorted(results) for row in tables[i]]
        if not records:
            raise ValueError(f"无可归档数据 {name}")
        with (directory / f"{name}.csv").open("x", encoding="utf8", newline="") as out:
            writer = csv.DictWriter(out, fieldnames=list(records[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(records)
