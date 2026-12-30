"""先核对两档名义价格与个人区间，再用每拍真实 V30、W30 复算。"""

import csv
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import sys

from value import rhe, score

CODES = ("000812", "002156", "300260", "600101", "600610")
PRICE = (285, 2735, 3680, 1120, 755)
SHARES = (42105264, 102376600, 30570652, 178571428, 42384106)
SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2021))
CATEGORIES = ("floor", "negative", "neutral", "positive", "ceiling")


def insert(data, key, value):
    if key in data:
        raise ValueError(f"重复记录 {key}")
    data[key] = value


def count_signal(count, value):
    count["total"] += 1
    if value is None:
        return
    if not -10_000 <= value <= 10_000:
        raise ValueError(f"分数越界 {value}")
    if value == 0:
        count["neutral"] += 1
    elif value < 0:
        count["floor" if value == -10_000 else "negative"] += 1
    else:
        count["ceiling" if value == 10_000 else "positive"] += 1


def report(count):
    values = {k: count[k] for k in CATEGORIES}
    return dict(total=count["total"], valid=sum(values.values()), **values)


def initial(line):
    kind, day, code, i, family, owner, price, free, _, _, low, high = (
        line.strip().split(",")
    )
    i, owner, price = map(int, (i, owner, price))
    if not (
        (kind, day, family, code) == ("I", "1", "Inst", CODES[i])
        and owner in range(501, 526)
        and 2 * int(free) == SHARES[i]
        and price in (PRICE[i], rhe(PRICE[i] * 20_000, 755))
    ):
        raise ValueError(f"初始条件不符 {line}")
    # I 没有个人条目留空，估值不可用输出探针的 -1,-2；两者均不能打分。
    bounds = None
    if (low, high) not in (("", ""), ("-1", "-2")):
        bounds = int(low), int(high)
        if not 0 < bounds[0] <= bounds[1]:
            raise ValueError(f"非法估值 {line}")
    return (i, owner), (price, bounds)


def write(path, rows):
    if not rows:
        raise ValueError(f"无汇总数据 {path}")
    with path.open("x", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def snapshots(path):
    data = {}
    with path.open() as f:
        for line in f:
            if line.startswith("I,1,"):
                insert(data, *initial(line))
    if len(data) != 125:
        raise ValueError(f"首日快照不完整 {path} {len(data)}")
    return data


def pair(job):
    root, seed, mode = job
    cache = root / ("value" if mode == "matched" else "base")
    arms = (17, 317) if mode == "matched" else (16, 316)
    old, new = [snapshots(cache / f"arm-{a}/{seed}.log") for a in arms]
    if mode == "matched" and old != snapshots(root / f"base/arm-16/{seed}.log"):
        raise ValueError(f"原价估值对照变化 {seed}")
    counters = defaultdict(Counter)
    for key in old:
        i, _ = key
        low_price, lo = old[key]
        high_price, hi = new[key]
        if low_price != PRICE[i] or high_price != rhe(low_price * 20_000, 755):
            raise ValueError(f"价档不符 {seed} {key}")
        for code in ("all", CODES[i]):
            for arm, price, bounds in (
                ("original", low_price, lo),
                ("high", high_price, hi),
            ):
                count = counters[code, arm]
                count_signal(count, score(price, *bounds) if bounds else None)
                if lo and hi:
                    count["paired"] += 1
                    count["equal_range"] += int(lo == hi)
                    if mode == "base" and lo != hi:
                        raise ValueError(f"两档主线首日区间不同 {seed} {key} {lo} {hi}")
                    if mode == "matched":
                        # 两个已舍入到分的端点换算前后误差上界为 0.5 × (20000/755+1) 分。
                        for a, b in zip(lo, hi, strict=True):
                            if abs(20_000 * a - 755 * b) * 2 > 20_000 + 755:
                                raise ValueError(
                                    f"两档校正后区间不成比例 {seed} {key} {lo} {hi}"
                                )
    return mode, seed, counters


def summarize(root, output, modes):
    jobs = [(root, seed, mode) for mode in modes for seed in SEEDS]
    aggregate = defaultdict(Counter)
    with ProcessPoolExecutor(16) as pool:
        for mode, seed, counters in pool.map(pair, jobs):
            for (code, arm), c in counters.items():
                aggregate[mode, "all", code, arm].update(c)
                if code == "all":
                    aggregate[mode, str(seed), code, arm].update(c)
    rows = [
        dict(
            group=mode,
            seed=seed,
            code=code,
            price=arm,
            **report(c),
            paired=c["paired"],
            equal_range=c["equal_range"],
        )
        for (mode, seed, code, arm), c in sorted(aggregate.items())
    ]
    write(output, rows)
    for row in rows:
        if row["seed"] == "all" and row["code"] == "all":
            print(row)


if __name__ == "__main__":
    summarize(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
