"""分钟档连续竞价封涨拍、失去队列与下一拍动量买单。输入一个完整的 intraday_trace 文件。"""
import csv
from dataclasses import asdict, dataclass
import json
from pathlib import Path
from typing import Optional
import sys


@dataclass
class Session:
    first: Optional[int] = None
    loss: Optional[int] = None
    duration: int = 0
    reseals: int = 0
    sealed: bool = False
    momentum_bids: int = 0
    momentum_qty: int = 0
    loss_upper_sold: Optional[int] = None
    prior_upper_bid: Optional[int] = None
    loss_terminations: Optional[int] = None

    def tick(self, tick, sealed):
        if sealed:
            if self.first is None:
                self.first = tick
            elif not self.sealed:
                self.reseals += 1
            if self.loss is None:
                self.duration += 1
        elif self.sealed and self.loss is None:
            self.loss = tick
        self.sealed = sealed


def audit(lines):
    it = iter(lines)
    start = json.loads(next(it))
    if start["type"] != "start" or start["ticks_per_minute"] != 1:
        raise ValueError("仅支持从首日开始的完整分钟档")
    days, prior, sales, terminated, ticks = {}, {}, {}, {}, {}
    for line in it:
        row = json.loads(line)
        if row["seed"] != start["seed"]:
            raise ValueError("种子不符")
        kind = row["type"]
        if kind == "end":
            if next(it, None) is not None:
                raise ValueError("end 后仍有数据")
            break
        key = row["date"], row["code"]
        if row["phase"] != "Continuous":
            continue
        if key not in days:
            days[key] = Session()
        day = days[key]
        tick = row["tick"]
        if tick != 16 + ticks.get(key, 0):
            raise ValueError(f"{key} 连续竞价拍不连续")
        if kind == "tick":
            ticks[key] = ticks.get(key, 0) + 1
            bids = row["bids"]
            sealed = bool(bids) and not row["asks"] and bids[0][0] == row["upper"]
            day.tick(tick, sealed)
            if day.loss == tick:
                day.prior_upper_bid = prior[key][1]
                day.loss_upper_sold = sales.get(key, 0)
                day.loss_terminations = terminated.get(key, 0)
            prior[key] = (row["upper"], bids[0][1] if sealed else 0)
            sales[key] = terminated[key] = 0
        elif day.sealed:
            if kind == "order":
                order = row["fact"]["kind"]["Submitted"]
                if order["side"] == "Buy" and order["motive"] == {"Hot": {"style": "Momentum"}}:
                    day.momentum_bids += 1
                    day.momentum_qty += int(order["qty"])
            elif kind == "trade" and row["side"] == "Sell" and row["price_cents"] == prior[key][0]:
                sales[key] += row["qty"]
            elif kind == "cancel":
                terminated[key] += 1
    else:
        raise ValueError("缺少 end")
    dates = {date for date, _ in days}
    if len(dates) != start["days"] or ticks != {(d, c): 237 for d in dates for c in start["codes"]}:
        raise ValueError("股票日或连续竞价拍数不足")
    return [dict(seed=start["seed"], date=d, code=c, **asdict(day))
            for (d, c), day in sorted(days.items())]


if __name__ == "__main__":
    with Path(sys.argv[1]).open() as f:
        result = audit(f)
    writer = csv.DictWriter(sys.stdout, fieldnames=result[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(result)
