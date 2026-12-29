"""沿用 R18 的分时口径，按种子、交易日和个股配对 Real 修复前后的行情。"""

import argparse
import csv
import json
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from statistics import median_low

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r17.shape import measure  # noqa: E402

SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2021))
TARGET = "600610"
FIXED = (2004, 1, TARGET)
CODES = ("000812", "002156", "300260", "600101", TARGET)
HEADER = "day,date,code,tick,prev,last,qty,amount,bid,ask,own,buy,sell".split(",")
NAMES = ("修复前", "修复后")


def pack(rows, bar):
    stats = measure(rows)
    prev, close, low, high, lower, upper, qty = (
        int(bar[k]) for k in "prev close low high lower upper qty".split()
    )
    if (
        prev <= 0
        or not lower <= low <= close <= high <= upper
        or (stats["close"] if qty else prev) != close
        or stats["qty"] != qty
    ):
        raise ValueError("日线价格或分时成交总量不符")
    pts = []
    price = None
    volume = amount = 0
    for t, last, q, value, bid, ask, _, buy, sell in rows:
        if t not in (10, 255) and not 16 <= t <= 252:
            continue
        if q:
            if not low <= last <= high or not q * low <= value <= q * high:
                raise ValueError(f"第 {t} 拍末价或成交额超出日内范围")
            price = last
        volume += q
        amount += value
        pts.append(
            [t, price, amount / volume if volume else None, q, bid, ask, buy, sell]
        )
    return dict(
        pts=pts,
        prev=prev,
        close=close,
        **{
            k: stats[k]
            for k in "qty zero two flat silent cross peak5 peak5_tick buy sell".split()
        },
    )


def pulse(lines):
    """仅统计首日 510 在 600610 的计划买单，异户主动成交按受理拍归属。"""
    result = {t: [0, 0] for t in range(185, 204)}
    for line in lines:
        if not line.startswith("O,1,"):
            continue
        _, _, tick, stock, action, buy, sell, size, *rest = line.strip().split(",")
        t = int(tick)
        if t not in result or stock != "4" or buy != "P" or rest[0] != "510":
            continue
        q = int(size)
        row = result[t]
        if action == "N" and sell == "B":
            row[0] += q
        elif action == "B" and rest[1] != "510":
            if int(rest[2]) != t or q <= 0 or row[1] + q > row[0]:
                raise ValueError(f"第 {t} 拍机构主动成交超过受理量或时钟不符")
            row[1] += q
    return result


def snapshots(lines):
    changes = {}
    seen = set()
    reader = csv.DictReader(lines)
    if (
        reader.fieldnames
        != "day,tick,stock,owner,style,plan,version,side,target,filled,remaining,status,held".split(
            ","
        )
    ):
        raise ValueError("计划快照列名不符")
    for r in reader:
        if (r["day"], r["stock"], r["owner"]) != ("1", "4", "510"):
            continue
        t = int(r["tick"])
        if t > 203:
            continue
        state = {
            k: int(r[k])
            for k in ("plan", "version", "target", "filled", "remaining", "held")
        }
        if (
            min(state.values()) < 0
            or max(0, state["target"] - state["filled"]) != state["remaining"]
        ):
            raise ValueError(f"第 {t} 拍计划目标、成交和剩余不符")
        key = t, state["plan"]
        if key in seen or r["side"] not in ("Buy", "Sell"):
            raise ValueError(f"计划快照重复或方向错误 {key}")
        seen.add(key)
        if t not in changes or changes[t]["plan"] < state["plan"]:
            changes[t] = dict(state, side=r["side"], status=r["status"])
    current = None
    out = {}
    for t in range(204):
        if t in changes and (current is None or changes[t]["plan"] >= current["plan"]):
            current = changes[t]
        if t >= 185:
            out[t] = current
    return out


def read(job):
    root, arm, seed, days = job
    path = root / f"arm-{arm}" / str(seed)
    bars = {}
    with path.with_suffix(".csv").open() as stream:
        for row in csv.DictReader(stream):
            key = row["date"], row["code"]
            if key in bars or int(row["seed"]) != seed:
                raise ValueError(f"重复日线或种子错误 {path} {key}")
            bars[key] = row
    dates = sorted({date for date, _ in bars})
    if len(dates) != days or set(bars) != {(d, c) for d in dates for c in CODES}:
        raise ValueError(f"日线缺股或缺日 {path}")
    if int(bars[dates[0], TARGET]["prev"]) != (20000 if arm >= 300 else 755):
        raise ValueError(f"初价与对照组不符 {path}")
    minutes = defaultdict(list)
    with path.with_suffix(".minute").open() as stream:
        reader = csv.reader(stream)
        if next(reader) != HEADER:
            raise ValueError(f"分钟列名不符 {path}")
        for day, date, code, tick, prev, *data in reader:
            d = int(day)
            if (
                not 1 <= d <= days
                or date != dates[d - 1]
                or prev != bars[date, code]["prev"]
            ):
                raise ValueError(f"分时日期或昨收不符 {path} {d} {code}")
            minutes[d, code].append((int(tick), *(int(s) if s else None for s in data)))
    result = {}
    for day, date in enumerate(dates, 1):
        for code in CODES:
            key = seed, day, code
            chart = pack(minutes[day, code], bars[date, code])
            chart["date"] = date
            if key == FIXED:
                with path.with_suffix(".log").open() as f:
                    orders = pulse(f)
                with path.with_suffix(".plans").open() as f:
                    plans = snapshots(f)
                buys = {p[0]: p[6] for p in chart["pts"]}
                if any(active > buys[t] for t, (_, active) in orders.items()):
                    raise ValueError(f"机构主动买量超过市场主动买量 {path}")
                chart["review"] = [[t, *row, plans[t]] for t, row in orders.items()]
            result[key] = chart
    return arm, result


def compare(a, b):
    if not a or a.keys() != b.keys():
        raise ValueError("缺少修复前后同种子、股票及交易日的配对")
    for key, left in a.items():
        right = b[key]
        if left["date"] != right["date"] or (
            key[1] == 1 and left["prev"] != right["prev"]
        ):
            raise ValueError(f"交易日期或初始价格不符 {key}")
    return {k: (a[k], b[k]) for k in sorted(a)}


def after_declines(groups):
    """限定前面连续三个交易日在两条路径都成交并且收跌。"""
    selected = []
    streak = defaultdict(int)
    for key in sorted(groups):
        seed, day, stock = key
        if streak[seed, stock] >= 3:
            selected.append(key)
        down = all(r["qty"] and r["close"] < r["prev"] for r in groups[key])
        streak[seed, stock] = streak[seed, stock] + 1 if down else 0
    return selected


def pick(groups):
    labels = defaultdict(list)
    labels[FIXED].append("账户 510 复核")
    for code in CODES:
        keys = [k for k in groups if k[2] == code]
        if not keys:
            continue
        mid = median_low(groups[k][0]["zero"] for k in keys)
        labels[next(k for k in keys if groups[k][0]["zero"] == mid)].append(
            "修复前中位活跃"
        )
    for field, lower, higher in (
        ("flat", "同价缩短最多", "同价延长最多"),
        ("two", "双向减少最多", "双向增加最多"),
        ("qty", "成交减少最多", "成交增加最多"),
    ):

        def change(k):
            return groups[k][1][field] - groups[k][0][field]

        for s, label in [(-1, lower), (1, higher)]:
            k = max(groups, key=lambda k: s * change(k))
            if s * change(k) > 0:
                labels[k].append(label)
    for i, name in enumerate(NAMES):
        for field, label in (
            ("peak5", "五分钟量最大"),
            ("cross", "均价穿越最多"),
            ("silent", "最长无量"),
        ):
            k = max(groups, key=lambda k: groups[k][i][field])
            labels[k].append(name + label)
    common = after_declines(groups)
    if common:

        def net_change(k):
            a, b = groups[k]
            return (b["buy"] - b["sell"]) - (a["buy"] - a["sell"])

        for sign, desc in [(-1, "减少"), (1, "增加")]:
            k = max(common, key=lambda k: sign * net_change(k))
            if sign * net_change(k) > 0:
                labels[k].append(f"共同连跌后净主动买量{desc}最多")
    return labels


def render(root, name, groups):
    out = root / "charts" / name
    out.mkdir(parents=True, exist_ok=True)
    samples = []
    with (out / "samples.csv").open("w") as f:
        writer = csv.writer(f)
        writer.writerow("id seed day code date labels".split())
        for n, (k, labels) in enumerate(pick(groups).items(), 1):
            pair = groups[k]
            label = "、".join(labels)
            writer.writerow([n, *k, pair[0]["date"], label])
            samples.append(
                dict(
                    seed=k[0],
                    day=k[1],
                    code=k[2],
                    date=pair[0]["date"],
                    labels=label,
                    charts=pair,
                )
            )
    payload = dict(
        names=NAMES,
        title="原价" if name == "original" else "600610 初价 200 元",
        samples=samples,
    )
    template = (HERE / "gallery.html").read_text()
    if template.count("<!--DATA-->") != 1:
        raise ValueError("图廊模板缺少唯一数据入口")
    text = json.dumps(
        payload, ensure_ascii=False, separators=(",", ":"), allow_nan=False
    )
    (out / "index.html").write_text(
        template.replace("<!--DATA-->", text.replace("<", r"\u003c"))
    )
    print(f"{out} 核对 {len(groups)} 对股票日，展示 {len(samples)} 组样本", flush=True)


def main(root, seeds=SEEDS, days=25):
    if 2004 not in seeds or len(set(seeds)) != len(seeds) or days < 1:
        raise ValueError("需要独立种子、2004 固定样本和正交易日数")
    print(f"分时逐拍核验 {min(24, 2 * len(seeds))} 路并行", flush=True)
    with ProcessPoolExecutor(min(24, 2 * len(seeds))) as pool:
        for name, before, after in (("original", 16, 17), ("200", 316, 317)):
            jobs = [(root, arm, s, days) for arm in (before, after) for s in seeds]
            lookup = defaultdict(dict)
            for arm, series in pool.map(read, jobs):
                lookup[arm].update(series)
            render(root, name, compare(lookup[before], lookup[after]))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument(
        "--seeds", type=lambda s: tuple(map(int, s.split(","))), default=SEEDS
    )
    parser.add_argument("--days", type=int, default=25)
    main(**vars(parser.parse_args()))
