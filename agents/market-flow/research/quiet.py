"""对完整分钟档提取全天零成交的盘口和已受理订单。"""
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import asdict, dataclass
import json
import sys


@dataclass
class Book:
    ticks: int = 0
    both: int = 0
    nearest: int | None = None
    changes: int = 0
    bid: int | None = None
    ask: int | None = None
    buy: int = 0
    sell: int = 0
    retail_buy: int = 0
    retail_sell: int = 0
    traded: int = 0

    def quote(self, bids, asks):
        self.ticks += 1
        if not bids or not asks:
            return
        bid, ask = bids[0][0], asks[0][0]
        if ask <= bid:
            raise ValueError("连续竞价拍末买卖价重叠")
        if self.both and (bid, ask) != (self.bid, self.ask):
            self.changes += 1
        self.bid, self.ask = bid, ask
        self.both += 1
        self.nearest = ask - bid if self.nearest is None else min(self.nearest, ask - bid)


def read(path):
    with open(path) as stream:
        rows = map(json.loads, stream)
        start = next(rows)
        if start["type"] != "start" or start["ticks_per_minute"] != 1:
            raise ValueError("需使用分钟档")
        seed = start["seed"]
        books, closed, result = {}, set(), []
        for r in rows:
            if r["seed"] != seed:
                raise ValueError("种子不一致")
            if r["type"] == "end":
                if next(rows, None) is not None:
                    raise ValueError("结束后仍有记录")
                break
            key = r["date"], r["code"]
            if key in closed or key[1] not in start["codes"]:
                raise ValueError(f"{key} 已日结或证券未声明")
            if key not in books:
                books[key] = Book()
            b = books[key]
            if r["type"] == "order":
                order = r["fact"]["kind"]["Submitted"]
                if order["side"] not in ("Buy", "Sell"):
                    raise ValueError("未知方向")
                buy = order["side"] == "Buy"
                b.buy += buy
                b.sell += not buy
                if isinstance(order["motive"], dict) and "Retail" in order["motive"]:
                    b.retail_buy += buy
                    b.retail_sell += not buy
            elif r["type"] == "trade":
                b.traded += r["qty"]
            elif r["type"] == "tick":
                if r["phase"] == "Continuous":
                    b.quote(r["bids"], r["asks"])
                if r["day_end"]:
                    if b.ticks != 237 or r["bar"]["volume"] != b.traded:
                        raise ValueError(f"{key} 拍数或成交量不一致")
                    if not b.traded:
                        result.append(dict(seed=seed, date=key[0], code=key[1], **asdict(b)))
                    closed.add(key)
            elif r["type"] not in ("quote", "cancel"):
                raise ValueError("未知类型")
        else:
            raise ValueError("缺少 end")
        if len(closed) != start["days"] * len(start["codes"]) or closed != books.keys():
            raise ValueError("股票日不完整")
        return seed, result


if __name__ == "__main__":
    with ProcessPoolExecutor(max_workers=min(8, len(sys.argv)-1)) as pool:
        data = sorted(pool.map(read, sys.argv[1:]))
    if len(set(seed for seed, _ in data)) != len(data):
        raise ValueError("种子重复")
    writer = csv.DictWriter(sys.stdout, ["seed", "date", "code", *asdict(Book())], lineterminator="\n")
    writer.writeheader()
    for _, rows in data:
        writer.writerows(rows)
