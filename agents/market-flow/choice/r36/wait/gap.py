"""核实个人 PositionRisk 卖方跨越空档前，等待反馈改变了哪一次主动判断。"""

import csv
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path
from review import parse, check, stamp, SEEDS

FIELDS = "down over500 seller risk recalled linked became_active budget_reverts passive_cross reviewed tested".split()


def roll(seed, tick, owner):
    # 复现 npc_rng_seed、dispersion_seed 与 SplitMix64 首次取样，所有乘法按 u64 截断。
    mask = (1 << 64) - 1
    step = 0x9E3779B97F4A7C15
    z = ((seed ^ tick * step ^ owner * 0x6A09E667F3BCC908 ^ step) + step) & mask
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & mask
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & mask
    return ((z ^ (z >> 31)) >> 11) / (1 << 53)


def budget(anchor, chase):
    check(anchor > 0 and 0 <= chase <= 1, anchor, chase)
    return max(1, anchor * (10000 + 4 * int(chase * 10000 + 0.5)) // 100000000)


def decision(draw, urge, imbalance, last, minute, allowance, spread):
    # 只限双边时 PositionRisk 主卖，不与封板或其他动机混算。
    check(
        0 <= draw < 1 and 0 <= urge < 1 and spread > 0 and allowance > 0 and last > 0,
        draw,
        urge,
    )
    moving = max(-1, min(1, (last - minute) / minute / 0.025)) if minute > 0 else 0
    sentiment = max(
        -1, min(1, 0.55 * moving + 0.25 * max(-1, min(1, imbalance)) + 0.20 * (-0.80))
    )
    p = max(
        0.15, min(0.72, 0.28 + 0.38 * max(-sentiment, 0) + 0.30 * max(sentiment, 0))
    )
    return tuple(
        draw * (1 - u) < p for u in (0, urge, urge * min(1, allowance / spread))
    )


def jump(previous, now, old, price):
    check(
        16 <= previous <= now <= 252 and min(old, price) > 0, previous, now, old, price
    )
    return not (previous < 136 <= now) and 100 * (old - price) >= old


def read(job):
    root, v, a, s = job
    count = Counter()
    book = {}
    waits = {}
    risk = {}
    events = []
    prev = {}
    with (root / v / f"arm-{a}" / f"{s}.log").open() as f:
        for line in f:
            if line.startswith("H31,"):
                x = line.split(",")
                key = int(x[1]), int(x[3])
                q = int(x[9]), int(x[10]), float(x[19]), int(x[13]), int(x[7])
                check(book.setdefault(key, q) == q, line)
            elif line.startswith("W36,"):
                x = line.split(",")
                if x[4] in ("review", "recall"):
                    key = int(x[1]), int(x[2]), int(x[3])
                    check(key not in waits, line)
                    waits[key] = x[4], float(x[9])
            elif line.startswith("R31,") and ",PositionRisk," in line:
                r = parse(line)
                if (
                    16 <= stamp(r.tick) <= 252
                    and r.want < 0
                    and r.reason == "PositionRisk"
                ):
                    risk[r.tick, r.owner, r.code] = r
            elif line.startswith("O,"):
                x = line.split(",")
                if x[4] not in ("B", "S"):
                    continue
                d, t, i, p = map(int, (x[1], x[2], x[3], x[12]))
                key = d, i
                if key in prev:
                    prior, old = prev[key]
                    if jump(prior, t, old, p):
                        count["down"] += 1
                        count["over500"] += int(20 * (old - p) >= old)
                        if x[4] == "S" and x[6] == "R":
                            count["seller"] += 1
                            events.append(
                                ((d - 1) * 255 + t, int(x[9]), i, old, p, int(x[7]))
                            )
                prev[key] = t, p
    predictions = {}
    for key, (kind, u) in waits.items():
        if key not in risk:
            continue
        count["reviewed"] += 1
        t, o, i = key
        if (t, i) not in book:
            continue
        r = risk[key]
        bid, ask, imb, last, minute = book[t, i]
        check((bid, ask) == (r.bid, r.ask), r, bid, ask)
        draw = roll(s, t, o)
        allowance = budget(r.anchor, r.chase)
        old, new, limited = decision(draw, u, imb, last, minute, allowance, ask - bid)
        actual = limited if v == "wait_budget" else new
        check(actual == r.take, r, old, new, limited, draw, u, imb, last, minute)
        predictions[key] = kind, draw, allowance, old, new, limited
        count["tested"] += 1
    cases = []
    for t, o, i, old, p, q in events:
        key = t, o, i
        if key not in risk:
            continue
        count["risk"] += 1
        if key not in waits:
            continue
        count["recalled"] += 1
        check(waits[key][0] == "recall", key)
        if key not in predictions:
            continue
        kind, draw, allowance, unassisted, unlimited, limited = predictions[key]
        r = risk[key]
        check(0 < r.limit <= p and r.intents > 0, key, r, p)
        count["linked"] += 1
        count["passive_cross"] += int(not r.take)
        count["became_active"] += int(r.take and not unassisted)
        count["budget_reverts"] += int(r.take and not limited)
        cases.append(
            dict(
                version=v,
                arm=a,
                seed=s,
                tick=t,
                owner=o,
                code=i,
                previous=old,
                price=p,
                qty=q,
                bid=r.bid,
                ask=r.ask,
                allowance=allowance,
                draw=draw,
                urge=waits[key][1],
                actual=r.take,
                plain=int(unassisted),
                assisted=int(unlimited),
                limited=int(limited),
            )
        )
    return dict(version=v, arm=a, seed=s, **{k: count[k] for k in FIELDS}), cases


def main(root, out, versions):
    jobs = [(root, *args) for args in product(versions, (16, 316), SEEDS)]
    print(len(jobs), "局，14 路复核大幅向下跳价", flush=True)
    rows = []
    cases = []
    with ProcessPoolExecutor(14) as pool:
        for row, examples in pool.map(read, jobs):
            rows.append(row)
            cases.extend(examples)
    if "wait_adapt" in versions:
        check(
            any(
                r["arm"] == 16
                and r["seed"] == 2001
                and r["tick"] == 329
                and r["owner"] == 230
                and r["price"] == 2867
                and r["plain"] == r["limited"] == 0
                and r["assisted"] == 1
                for r in cases
                if r["version"] == "wait_adapt"
            ),
            "缺失已定位的第 2 日反例",
        )
    check(cases, "样本中没有可复算的重报卖出跳价")
    for name, data in [("gaps", rows), ("examples", cases)]:
        with (out / (name + ".csv")).open("x") as f:
            w = csv.DictWriter(f, fieldnames=data[0], lineterminator="\n")
            w.writeheader()
            w.writerows(data)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
