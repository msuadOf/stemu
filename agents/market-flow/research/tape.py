"""按日重放分钟档，分离封涨后的成交区间、首次最低点与相邻成交下跳。"""
import csv
import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from valuation.legs import reason


def breakdown(trades, seal, loss, upper, prev):
    """输入依发布顺序排列，允许先失去封单再成交，也允许仅收盘竞价出现板下成交。"""
    first = next((i for i, t in enumerate(trades)
                  if t["tick"] > seal and t["price_cents"] < upper), None)
    result = dict(seal=seal, loss=loss, prev=prev, upper=upper)
    if first is None:
        return dict(result, **dict.fromkeys(FIELDS))
    after = trades[first:]
    prices = [t["price_cents"] for t in after]
    continuous = [t["price_cents"] for t in after if t["phase"] == "Continuous"]
    bottom = first + prices.index(min(prices))
    # 只找第一次抵达最低点之前的下跳，包含第一笔板下成交与其上一笔的差。
    falls = [(trades[i-1]["price_cents"] - trades[i]["price_cents"], i)
             for i in range(max(first, 1), bottom+1)
             if trades[i-1]["price_cents"] > trades[i]["price_cents"]]
    hot = [(i, t) for i, t in enumerate(after, first)
           if t["price_cents"] < upper and t["motive"].startswith("Hot.")]
    result.update(hot_qty_below=sum(t["qty"] for _, t in hot),
                  hot_qty_to_low=sum(t["qty"] for i, t in hot if i <= bottom),
                  hot_active_to_low=sum(t["qty"] for i, t in hot if i <= bottom and t["side"] == "Sell"),
                  first=after[0]["tick"], low_tick=trades[bottom]["tick"],
                  low=min(prices), high=max(prices),
                  range_pct=round(100*(max(prices)-min(prices))/prev, 5),
                  continuous_range_pct=round(100*(max(continuous)-min(continuous))/prev, 5)
                  if continuous else None,
                  drawdown_pct=round(100*(upper-min(prices))/upper, 5),
                  sell_qty_to_low=sum(t["qty"] for t in trades[first:bottom+1] if t["side"] == "Sell"))
    if not falls:
        return dict(result, **dict.fromkeys(JUMP))
    drop, i = max(falls, key=lambda x: x[0])
    t, last = trades[i], trades[i-1]
    book = t["before"]
    return dict(result, jump_cents=drop, jump_tick=t["tick"], gap_ticks=t["tick"]-last["tick"],
                from_cents=last["price_cents"], to_cents=t["price_cents"], qty=t["qty"],
                active=t["side"], phase=t["phase"], seller=t["seller"], sell_order=t["sell_order"],
                motive=t["motive"], bid=book["bid_cents"], bid_depth=int(book["bid_depth"]),
                ask=book["ask_cents"])


JUMP = "jump_cents jump_tick gap_ticks from_cents to_cents qty active phase seller sell_order motive bid bid_depth ask".split()
FIELDS = "first low_tick low high range_pct continuous_range_pct drawdown_pct sell_qty_to_low hot_qty_below hot_qty_to_low hot_active_to_low".split() + JUMP


def analyze(rows):
    start = next(rows)
    if start["type"] != "start" or start["ticks_per_minute"] != 1:
        raise ValueError("需要完整分钟档")
    seed = start["seed"]
    days, closed, output = {}, set(), []
    for row in rows:
        if row["seed"] != seed:
            raise ValueError("种子不一致")
        kind = row["type"]
        if kind == "end":
            if next(rows, None) is not None:
                raise ValueError("end 后仍有数据")
            break
        key = row["date"], row["code"]
        if key in closed or key[1] not in start["codes"]:
            raise ValueError(f"{key} 已日结或证券未知")
        if key not in days:
            days[key] = dict(tick=0, orders={}, trades=[], seal=None, loss=None)
        day = days[key]
        tick = row["tick"]
        if day["tick"] + 1 != tick:
            raise ValueError(f"{key} 第 {tick} 拍不连续")
        if kind == "order":
            order = row["fact"]["kind"]["Submitted"]
            if order["order"] in day["orders"]:
                raise ValueError(f"{key} 重复委托")
            day["orders"][order["order"]] = order
        elif kind == "trade":
            sell = day["orders"][row["sell_order"]]
            if sell["side"] != "Sell" or int(sell["account"]) != row["seller"] or row["qty"] <= 0:
                raise ValueError(f"{key} 成交与委托不一致")
            row["motive"] = reason(sell["motive"])
            day["trades"].append(row)
        elif kind == "tick":
            day["tick"] = tick
            if tick == 1:
                if day["trades"] or row["last_cents"] <= 0:
                    raise ValueError(f"{key} 缺昨收")
                day["prev"] = row["last_cents"]
            if row["phase"] == "Continuous":
                sealed = row["bids"] and not row["asks"] and row["bids"][0][0] == row["upper"]
                if sealed and day["seal"] is None:
                    day["seal"] = tick
                if not sealed and day["seal"] is not None and day["loss"] is None:
                    day["loss"] = tick
            if row["day_end"]:
                if tick != 255 or row["bar"]["volume"] != sum(t["qty"] for t in day["trades"]):
                    raise ValueError(f"{key} 拍数或日成交量不符")
                if day["seal"] is not None:
                    detail = breakdown(day["trades"], day["seal"], day["loss"], row["upper"], day["prev"])
                    if detail["loss"] is not None or detail["first"] is not None:
                        output.append(dict(seed=seed, date=key[0], code=key[1], **detail))
                closed.add(key)
                del days[key]
        elif kind not in ("quote", "cancel"):
            raise ValueError(f"未知事件 {kind}")
    else:
        raise ValueError("缺少 end")
    dates = {d for d, _ in closed}
    if days or len(dates) != start["days"] or len(closed) != len(dates)*len(start["codes"]):
        raise ValueError("日结不完整")
    return seed, output


def read(path):
    with Path(path).open() as source:
        return analyze(map(json.loads, source))


if __name__ == "__main__":
    paths = sys.argv[1:]
    if not paths:
        raise SystemExit("请传入至少一个完整的分钟档 JSONL")
    with ProcessPoolExecutor(max_workers=min(8, len(paths))) as pool:
        results = list(pool.map(read, paths))
    if len({seed for seed, _ in results}) != len(results):
        raise ValueError("种子重复")
    writer = csv.DictWriter(sys.stdout, fieldnames="seed date code seal loss prev upper".split() + FIELDS,
                            lineterminator="\n")
    writer.writeheader()
    for _, rows in sorted(results):
        writer.writerows(rows)
