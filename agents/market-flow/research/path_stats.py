"""分钟档逐笔路径。与同一版本日级 CSV 逐日对账。"""
import csv
from dataclasses import dataclass, asdict
import json
import sys


@dataclass
class PathStats:
    qty: int = 0
    self_qty: int = 0
    pairs: int = 0
    gaps: int = 0
    low: int | None = None
    last: int | None = None
    bounce: int = 0

    def trade(self, price, qty, same, continuous):
        if price <= 0 or qty <= 0:
            raise ValueError("成交量价必须为正")
        self.qty += qty
        if same:
            self.self_qty += qty
        if continuous and self.last is not None:
            self.pairs += 1
            self.gaps += (self.last - price) * 100 >= self.last
        self.low = price if self.low is None else min(self.low, price)
        self.bounce = max(self.bounce, price - self.low)
        self.last = price


def analyze(stream, daily):
    start = json.loads(next(stream))
    if start["type"] != "start" or start["ticks_per_minute"] != 1:
        raise ValueError("应使用分钟档")
    seed = start["seed"]
    days = {}
    closed = set()
    for line in stream:
        r = json.loads(line)
        if r["seed"] != seed:
            raise ValueError("种子不一致")
        if r["type"] == "end":
            if next(stream, None) is not None:
                raise ValueError("流未正确结束")
            break
        key = r["date"], r["code"]
        if key in closed or key[1] not in start["codes"]:
            raise ValueError(f"{key} 已日结或证券未知")
        if r["type"] == "trade":
            s = days.setdefault(key, PathStats())
            s.trade(r["price_cents"], r["qty"], r["buyer"] == r["seller"], r["phase"] == "Continuous")
        elif r["type"] == "tick" and r["day_end"]:
            s = days.setdefault(key, PathStats())
            closed.add(key)
            if s.qty != r["bar"]["volume"]:
                raise ValueError(f"{key} 未与日终量对齐")
        elif r["type"] not in ("tick", "order", "quote", "cancel"):
            raise ValueError("未知记录")
    else:
        raise ValueError("缺少 end")
    if closed != days.keys() or len(days) != len(daily) or len(days) != start["days"] * len(start["codes"]):
        raise ValueError("日数错误")
    for row in daily:
        key = row["date"], row["code"]
        s = days.pop(key)
        if (int(row["seed"]) != seed or int(row["qty"]) != s.qty or
                (s.qty and (s.last != int(row["close"]) or s.low != int(row["low"])))):
            raise ValueError(f"{key} 日线不符")
        yield dict(seed=seed, date=key[0], code=key[1], prev=row["prev"], **asdict(s))


if __name__ == "__main__":
    with open(sys.argv[1]) as stream, open(sys.argv[2]) as report:
        rows = list(analyze(stream, list(csv.DictReader(report))))
    writer = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
