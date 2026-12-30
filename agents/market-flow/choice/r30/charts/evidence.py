"""典型日逐笔核对。以真实到达撮合簿时的对手价判断是否触价。"""

import csv
from collections import Counter

EXAMPLES = ((503, 11), (2001, 24))
POSITIVE = "day tick account qty closed_at".split()
BALANCE = "aggressive passive auction remaining".split()
OPTIONAL = "price bid ask marketable".split()
COLUMNS = {
    *POSITIVE,
    *BALANCE,
    *OPTIONAL,
    "order",
    "source",
    "side",
    "reason",
    "rejection",
}


def parse(raw):
    extras = {"phase", "route", "style", "original", "plan", "review", "lower", "upper"}
    if raw.keys() not in (COLUMNS, COLUMNS | extras):
        raise ValueError(f"逐单字段不匹配 {raw.keys() ^ COLUMNS}")
    item = raw.copy()
    if "phase" in item:
        t = int(item["tick"])
        phase = (
            "CallAuction"
            if t <= 10
            else "PreOpen"
            if t <= 15
            else "Continuous"
            if t <= 252
            else "ClosingAuction"
        )
        if item["phase"] != phase:
            raise ValueError(f"市场阶段与夹具时钟不符 {raw}")
    for k in POSITIVE + BALANCE:
        item[k] = int(item[k])
    for k in OPTIONAL:
        item[k] = int(item[k]) if item[k] else None
    if (
        any(item[k] <= 0 for k in POSITIVE)
        or not item["order"].isdigit()
        or min(item[k] for k in BALANCE) < 0
        or sum(item[k] for k in BALANCE) != item["qty"]
        or not item["tick"] <= item["closed_at"] <= 255
        or item["source"] not in ("T", "P", "R", "H")
        or item["side"] not in ("Buy", "Sell")
        or not item["reason"]
        or (item["remaining"] == 0) != (item["reason"] == "Filled")
        or any(item[k] is not None and item[k] <= 0 for k in ("bid", "ask", "price"))
    ):
        raise ValueError(f"委托生命周期不一致 {raw}")
    rejection = item["rejection"]
    if rejection:
        if item["qty"] != item["remaining"]:
            raise ValueError(f"拒单仍有成交 {raw}")
    elif item["price"] is None:
        raise ValueError(f"非拒单缺少价格 {raw}")
    if not 16 <= item["tick"] <= 252 or rejection:
        if item["marketable"] is not None or item["aggressive"]:
            raise ValueError(f"集合竞价或拒单被标记为主动 {raw}")
    else:
        buy = item["side"] == "Buy"
        price = item["price"]
        opposite = item["ask" if buy else "bid"]
        crossed = opposite is not None and (
            price >= opposite if buy else price <= opposite
        )
        if item["marketable"] != int(crossed) or (item["aggressive"] and not crossed):
            raise ValueError(f"撮合前报价和可成交标志不一致 {raw}")
    return item


def totals(items):
    if len({r["order"] for r in items}) != len(items):
        raise ValueError("有重复委托")
    volume = Counter()
    b = s = tb = ts = 0
    for r in items:
        volume[r["side"]] += r["qty"] - r["remaining"]
        volume["active"] += r["aggressive"]
        volume["passive"] += r["passive"]
        if 16 <= r["tick"] <= 252:
            if r["side"] == "Buy":
                b += 1
                tb += r["source"] == "T"
            else:
                s += 1
                ts += r["source"] == "T"
    if volume["Buy"] != volume["Sell"] or volume["active"] != volume["passive"]:
        raise ValueError(f"成交两腿不符 {volume}")
    return dict(qty=volume["Buy"], b=b, s=s, tb=tb, ts=ts)


def examples(path, books):
    out = {}
    for price, arm in (("original", 16), ("200", 316)):
        for key, group in books[price].items():
            for seed, day in EXAMPLES:
                file = (
                    path / ("base" if key == "main" else key) / f"arm-{arm}/{seed}.csv"
                )
                with file.open() as f:
                    reader = csv.DictReader(f)
                    if "phase" not in reader.fieldnames:
                        raise ValueError(f"缺少阶段 {file}")
                    rows = [parse(raw) for raw in reader if int(raw["day"]) == day]
                ref = group["sample"][str(seed)]["stocks"]["600101"][day - 1]
                if any(ref[field] != n for field, n in totals(rows).items()):
                    raise ValueError(f"委托与日线或逐笔不符 {file} 第 {day} 日")
                out[f"{price}/{key}/{seed}/{day}"] = rows
    return out


def isolated(before, after):
    """只比较第 20 拍前已提交的事实。后续结果随模拟继续产生。"""
    if not before or not after or any(r["day"] != 11 for r in before + after):
        raise ValueError("一次复核应为种子 503 第 11 日")
    signal = "12884909382"
    fixed = set(before[0]) - {
        "closed_at",
        "aggressive",
        "passive",
        "auction",
        "reason",
        "rejection",
        "remaining",
        "review",
    }

    def history(day):
        return [{k: r[k] for k in fixed} for r in day if r["tick"] < 20]

    if history(before) != history(after):
        raise ValueError("一次复核前的申报或到达盘口已经不同")
    pair = {}
    for label, rows in (("main", before), ("review", after)):
        (target,) = [r for r in rows if r["order"] == signal]
        if (
            (
                target["source"],
                target["account"],
                target["side"],
                target["qty"],
                target["tick"],
                target["plan"],
            )
            != ("P", 525, "Sell", 2300, 16, "48")
            or label == "main"
            and target["reason"] != "DayEnd"
            or label == "review"
            and (
                target["closed_at"] != 20
                or target["reason"] not in ("Voluntary", "Reprice")
            )
        ):
            raise ValueError(f"一次复核的原始委托或撤单时点有误 {target}")
        facts = totals(rows)
        children = [
            r
            for r in rows
            if r["account"] == 525 and r["source"] == "P" and r["plan"] == "48"
        ]
        pair[label] = dict(qty=facts["qty"], children=children)
    return pair


def read_isolated(path, tapes):
    with path.open() as f:
        rows = [parse(r) for r in csv.DictReader(f)]
    return isolated(tapes["200/main/503/11"], rows)


def replayed(record, rows, trades):
    """每个合格股票日从头模拟一次，复算同计划后续委托与单边成交量。"""
    tick = int(record["tick"])
    (old,) = [r for r in rows if r["order"] == record["order"]]
    if (
        record["result"] != "filled"
        or old["source"] != "P"
        or any(
            str(old[k]) != record[k]
            for k in ("day", "account", "plan", "side", "price", "qty")
        )
        or any(r["day"] != old["day"] for r in rows)
        or not old["tick"] < tick == old["closed_at"]
        or record["end"] != "Voluntary"
        or old["reason"] != record["end"]
        or old["qty"] != old["remaining"]
    ):
        raise ValueError(f"复核结果与原始撤单不符 {record}")
    same = [
        r
        for r in rows
        if r["tick"] > tick
        and all(r[k] == old[k] for k in ("account", "plan", "source", "side"))
    ]
    if not same or any(
        str(same[0][k]) != record["new_" + k] for k in ("tick", "price", "qty")
    ):
        raise ValueError(f"同计划后续申报不符 {record}")
    # 连续竞价每笔主动实成均可由发起委托时刻归属。集合成交另取实际撮合时刻。
    qty = totals(rows)["qty"]
    active = Counter()
    for r in rows:
        if r["aggressive"]:
            active[r["tick"]] += r["aggressive"]
    auction = 0
    two = 0
    for r in trades:
        t = int(r["tick"])
        size = int(r["qty"])
        if 16 <= t <= 252:
            if (
                size != active.pop(t, 0)
                or int(r["buy"]) + int(r["sell"]) + int(r["own"]) != size
            ):
                raise ValueError(f"逐笔和分钟成交不符 {r}")
            two += int(r["buy"]) > 0 and int(r["sell"]) > 0
        else:
            auction += size
    if (
        active
        or 2 * auction != sum(r["auction"] for r in rows)
        or qty != sum(int(r["qty"]) for r in trades)
    ):
        raise ValueError(f"逐笔与成交总量不符 {record}")
    facts = dict(
        same_plan_qty=sum(r["qty"] - r["remaining"] for r in same),
        same_plan_aggressive=sum(r["aggressive"] for r in same),
        volume=qty,
        first_trade=int(trades[0]["tick"]),
        two=two,
    )
    if not facts["same_plan_qty"] or any(int(record[k]) != n for k, n in facts.items()):
        raise ValueError(f"单次复核成交与独立统计不符 {facts} {record}")


def read_replays(path, books, dates):
    out = {}
    for price, arm in (("original", 16), ("200", 316)):
        missing = {
            (seed, str(d), dates[d - 1])
            for seed, sample in books[price]["main"]["sample"].items()
            for d, r in enumerate(sample["stocks"]["600101"], 1)
            if r["no_trade"]
        }
        out[price] = dict(count=len(missing), trials=[])
        with (path / f"arm-{arm}.csv").open() as f:
            for item in csv.DictReader(f):
                identity = (item["seed"], item["day"], item["date"])
                if item["arm"] != str(arm) or identity not in missing:
                    raise ValueError(f"多余、重复或错位的零量日 {item}")
                missing.remove(identity)
                if item["result"] == "not_eligible":
                    continue
                file = path / f"{arm}-{item['seed']}-{item['day']}/orders.csv"
                with (file.parent / (item["seed"] + ".minute")).open() as stream:
                    trades = [
                        r
                        for r in csv.DictReader(stream)
                        if r["day"] == item["day"]
                        and r["code"] == "600101"
                        and int(r["qty"])
                    ]
                with file.open() as tape:
                    replayed(item, [parse(r) for r in csv.DictReader(tape)], trades)
                out[price]["trials"].append(item)
        if missing:
            raise ValueError(f"漏查基准零成交日 {missing}")
    check_profile(out)
    return out


def check_profile(out):
    """正文按本轮只触发高价档卖单的结果讲解，输入改变时须同步更新文案。"""
    trials = out["200"]["trials"]
    if (
        out["original"]["trials"]
        or any(r["side"] != "Sell" for r in trials)
        or not any((r["seed"], r["day"]) == ("503", "11") for r in trials)
    ):
        raise ValueError("单次复核的价档、方向或示例已变化，请重审图廊")
