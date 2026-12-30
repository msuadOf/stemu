"""核对独立统计表的盘口与逐笔极值，为异常路径提供精确定位。"""

import csv
from itertools import product
from math import isclose

FIELDS = ("jump_max_bp", "levels_max", "spread_max_bp")


def match(raw, day):
    fields = "two both one qty no_trade missing_bid both_missing frozen60 bid60"
    for field in fields.split():
        if day[field] != int(raw[field]):
            raise ValueError(f"股票日统计不一致 {field} {raw}")
    if day["touch"] != int(int(raw["lower"]) > 0):
        raise ValueError(f"触跌不一致 {raw}")


def confirm(source):
    r = source.copy()
    r["peak"] = float(r["peak"])
    for when in ("first", "last"):
        for field in ("tick", "price", "qty", "owner"):
            k = when + "_" + field
            r[k] = int(r[k])
            if r[k] <= 0:
                raise ValueError(f"极值字段有误 {r}")
        if r[when + "_side"] not in ("B", "S") or r[when + "_motive"] not in (
            "T",
            "P",
            "R",
            "H",
        ):
            raise ValueError(f"主动方向或动机未知 {r}")
    if (
        not 16 <= r["first_tick"] <= r["last_tick"] <= 252
        or r["first_tick"] < 136 <= r["last_tick"]
    ):
        raise ValueError(f"成交跨午休或时点有误 {r}")
    field = r["field"]
    if field not in FIELDS or r["scope"] != "all":
        raise ValueError(f"未知极值 {r}")
    if field != "jump_max_bp":
        r["active_qty"] = int(r["active_qty"])
        if r["active_qty"] < r["first_qty"] + r["last_qty"] or any(
            r["first_" + f] != r["last_" + f]
            for f in ("owner", "side", "motive", "order", "tick")
        ):
            raise ValueError(f"前后成交并非来自同一主动委托 {r}")
    if field == "levels_max":
        if not r["peak"].is_integer() or r["peak"] < 2:
            raise ValueError(f"跨档数有误 {r}")
    elif not isclose(
        r["peak"],
        10_000 * abs(r["first_price"] - r["last_price"]) / r["first_price"],
        abs_tol=1e-6,
    ):
        raise ValueError(f"成交价与极值不符 {r}")
    return r


def audit(folder, key, data):
    raw = data["prices"]
    idx = {date: i for i, date in enumerate(data["dates"])}
    seen = set()
    largest = {}
    with (folder / "daily.csv").open() as f:
        for r in csv.DictReader(f):
            p, v, seed, c, date = (
                r[k] for k in ("price", "version", "seed", "code", "date")
            )
            if v not in ("main", key) or r["lower"] not in ("0", "1"):
                raise ValueError(f"版本或触跌列不符 {r}")
            identity = (p, v, seed, c, date)
            if identity in seen:
                raise ValueError(f"重复股票日 {identity}")
            seen.add(identity)
            match(r, raw[p][int(v == key)]["sample"][seed]["stocks"][c][idx[date]])
            for field in FIELDS:
                largest[p, v, field] = max(
                    largest.get((p, v, field), 0), float(r[field])
                )
    if len(seen) != 13500:
        raise ValueError(f"缺少股票日 {key} {len(seen)}")
    result = []
    available = set(product(raw, ("main", key), FIELDS))
    with (folder / "examples.csv").open() as f:
        for line in csv.DictReader(f):
            r = confirm(line)
            ref = r["price"], r["version"], r["field"]
            if ref not in available or r["peak"] != largest[ref]:
                raise ValueError(f"重复极值或未达到逐日统计的最大值 {r}")
            if (r["price"], r["version"], r["seed"], r["code"], r["date"]) not in seen:
                raise ValueError(f"缺少极值对应的股票日 {r}")
            available.remove(ref)
            result.append(r | dict(day=idx[r["date"]] + 1))
    if available:
        raise ValueError(f"缺少极值 {available}")
    return result
