"""R30 双价轨迹验收。逐笔回接分时、日线，按票和种子列出不利路径。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path

from paths import liquidity, motion, paired
from r29.metrics.market import (
    CODES,
    HEADER,
    PRICES,
    SEEDS,
    cross_cv,
    keyed,
    read,
    write,
)

BASE = (
    "days two zero qty own no_trade silent60 upper lower active_buy active_sell".split()
)
BOOK = "bid60 frozen60 missing_bid ask_only both_missing starts15 rebid15 traded15 stalled15".split()
DEPTH = (
    "both one missing_ask quoted60 penny60 one_windows one_trade1 one_trade15".split()
)
PRINT = "active two_owners one_owner B_T B_P B_R B_H S_T S_P S_R S_H sweeps sweep_qty sweep5 sweep100 pairs jump100".split()
PEAK = "jump_max_bp levels_max spread_max_bp".split()
IDLE = "minutes both one gap_sum missing_bid missing_ask B S B_qty S_qty continuous_B continuous_S T_B P_B R_B H_B T_S P_S R_S H_S".split()
COUNTS = BASE + BOOK + DEPTH + PRINT
TRACK = "two two_owners one_owner zero no_trade silent60 frozen60 missing_bid lower quoted60 penny60 active sweeps sweep5 sweep100 jump100".split()


def decode(line):
    _, d, t, i, side, b, s, q, buy, sell, bt, st, price, bo, so = line.strip().split(
        ","
    )
    d, i = int(d), int(i)
    if not 1 <= d <= 25 or not 0 <= i < len(CODES):
        raise ValueError(f"未知成交 {line}")
    return d, i, (int(t), side, b, s, *map(int, (q, buy, sell, bt, st, price, bo, so)))


def verify_prints(rows, expected):
    last = qty = amount = own = buy = sell = 0
    for row in rows:
        side, q, last = row[1], row[4], row[9]
        qty += q
        amount += q * last
        if row[5] == row[6]:
            own += q
        elif side == "B":
            buy += q
        elif side == "S":
            sell += q
    if (last, qty, amount, own, buy, sell) != expected:
        raise ValueError(f"逐笔与分时成交不符 {rows[:3]} {expected}")


def scan(job):
    root, arm, seed = job
    path = root / f"arm-{arm}" / str(seed)
    daily = keyed(read(path.with_suffix(".csv")), ["date", "code"])
    dates = sorted({d for d, _ in daily})
    if len(dates) != 25 or daily.keys() != set(product(dates, CODES)):
        raise ValueError(f"日线或日历不全 {path}")
    bars = {
        (d, i): daily[date, c]
        for d, date in enumerate(dates, 1)
        for i, c in enumerate(CODES)
    }
    idle = {k: Counter(minutes=237) for k, b in bars.items() if not int(b["qty"])}
    fills = defaultdict(list)
    with path.with_suffix(".log").open() as f:
        for line in f:
            if not line.startswith("O,"):
                continue
            _, d, t, i, kind, rest = line.split(",", 5)
            if kind != "N":
                day, stock, point = decode(line)
                fills[day, stock, point[0]].append(point)
            elif (int(d), int(i)) in idle:
                x = idle[int(d), int(i)]
                m, side, size, _ = rest.split(",")
                if (
                    m not in ("T", "P", "R", "H")
                    or side not in ("B", "S")
                    or not 1 <= int(t) <= 255
                    or int(size) <= 0
                ):
                    raise ValueError(f"零量日委托异常 {line}")
                x[side] += 1
                x[side + "_qty"] += int(size)
                if 16 <= int(t) <= 252:
                    x["continuous_" + side] += 1
                    x[m + "_" + side] += 1
    auctions = Counter()
    ticks = defaultdict(list)
    trades = defaultdict(list)
    last = Counter()
    with path.with_suffix(".minute").open() as f:
        reader = csv.reader(f)
        if next(reader) != HEADER:
            raise ValueError(f"分时表头错误 {path}")
        for day, date, code, t, prev, px, q, m, bid, ask, own, buy, sell in reader:
            d, t, q, own, buy, sell = map(int, (day, t, q, own, buy, sell))
            i = CODES.index(code)
            k = d, i
            if (
                not 1 <= d <= 25
                or date != dates[d - 1]
                or prev != bars[k]["prev"]
                or t != last[k] + 1
            ):
                raise ValueError(f"时序或前收错位 {path} {date} {code} {t}")
            last[k] = t
            batch = fills.pop((d, i, t), [])
            verify_prints(batch, (int(px) if px else 0, q, int(m), own, buy, sell))
            trades[k].extend(batch)
            if 16 <= t <= 252:
                ticks[k].append(
                    (
                        t,
                        int(bid) if bid else None,
                        int(ask) if ask else None,
                        q,
                        buy,
                        sell,
                    )
                )
            else:
                auctions[k] += q
    if fills:
        raise ValueError(f"缺少对应的分时 {path}")
    rows = {}
    for k, bar in bars.items():
        d, i = k
        r = liquidity(ticks[k])
        r.update(motion(trades[k]))
        if r["two"] != r["two_owners"] + r["one_owner"]:
            raise ValueError(f"双向成交户数与分时不符 {path} {k}")
        r["qty"] = auctions[k] + sum(t[3] for t in ticks[k])
        r["no_trade"] = int(not r["qty"])
        r["lower"] = int(int(bar["lower_qty"]) > 0)
        r["upper"] = int(int(bar["upper_qty"]) > 0)
        if last[k] != 255 or int(bar["seed"]) != seed or r["qty"] != int(bar["qty"]):
            raise ValueError(f"日线与分时不符 {path} {k}")
        for side in ("lower", "upper"):
            q = sum(x[4] for x in trades[k] if x[9] == int(bar[side]))
            if q != int(bar[side + "_qty"]):
                raise ValueError(f"触板量不符 {side} {path} {k}")
        if k in idle:
            r.update(idle[k])
        rows[CODES[i], dates[d - 1]] = r
    return (arm, seed), rows


def choice(n, d):
    return 100 * n / d if d else None


def pool(rows):
    if not rows:
        raise ValueError("缺少统计样本")
    data = {k: sum(r[k] for r in rows) for k in COUNTS}
    data.update({k: max(r[k] for r in rows) for k in PEAK})
    for num, denom in (
        ("one_trade1", "one_windows"),
        ("one_trade15", "one_windows"),
        ("rebid15", "starts15"),
        ("stalled15", "starts15"),
        ("sweeps", "active"),
        ("sweep5", "active"),
        ("sweep100", "active"),
        ("jump100", "pairs"),
    ):
        data[num + "_pct"] = choice(data[num], data[denom])
    return data


def check(actual, expected, fields):
    for f in fields:
        if actual[f] != int(expected[f]):
            raise ValueError(f"指标不符 {f} {actual[f]} {expected[f]}")


def matched(before, after, field, code="all"):
    """以相同种子、证券、交易日核对危机状态的变动。"""
    if not before or before.keys() != after.keys():
        raise ValueError("状态比较的交易日不齐")
    states = Counter(
        (before[k][field], after[k][field]) for k in before if code in (k[0], "all")
    )
    if not states or states.keys() - set(product((0, 1), repeat=2)):
        raise ValueError(f"未覆盖可用的二值状态 {field}")
    return dict(added=states[0, 1], cleared=states[1, 0], kept=states[1, 1])


def maximal(data, field, code="all"):
    key = max((k for k in data if code in (k[0], "all")), key=lambda k: data[k][field])
    peak = data[key][field]
    return (*key, peak) if peak else (None, None, None)


def audit(root, out, name):
    jobs = [(root, a + i, s) for a in PRICES.values() for i in range(2) for s in SEEDS]
    print(f"逐笔与分时 24 进程复核 {len(jobs)} 局，版本 {name}", flush=True)
    with ProcessPoolExecutor(24) as workers:
        days = dict(workers.map(scan, jobs))
    metric = {}
    tail = {}
    for separate, suffix in ((True, "_seeds"), (False, "")):
        key = ["seed"] if separate else []
        metric[separate] = keyed(
            read(root / "metrics-results" / f"metrics{suffix}.csv"),
            ["arm", *key, "code"],
        )
        tailfile = "seeds.csv" if separate else "groups.csv"
        tail[separate] = keyed(
            [
                r
                for r in read(root / "tail" / tailfile)
                if separate or r["scope"] == "all"
            ],
            ["price", "version", *key, "code"],
        )
    market = []
    contrasts = []
    idle = []
    daily = []
    transitions = []
    stress = []
    for price, a in PRICES.items():
        groups = {}
        for i, version in enumerate(("main", name)):
            for seed in SEEDS:
                current = days[a + i, seed]
                if current.keys() != days[a, seed].keys():
                    raise ValueError(f"股票日未对齐 {price} {seed}")
                for (code, date), r in current.items():
                    key = dict(
                        price=price, version=version, seed=seed, code=code, date=date
                    )
                    if r["no_trade"]:
                        idle.append(key | {f: r[f] for f in IDLE})
                    daily.append(key | {f: r[f] for f in COUNTS + PEAK})
            for seed in (*SEEDS, "all"):
                separate = seed != "all"
                keys = [str(seed)] if separate else []
                block = defaultdict(list)
                for s in [seed] if separate else SEEDS:
                    for (code, _), r in days[a + i, s].items():
                        block[code].append(r)
                for code in (*CODES, "all"):
                    all_codes = code == "all"
                    m = pool(
                        [r for x in block.values() for r in x]
                        if all_codes
                        else block[code]
                    )
                    m["cv"] = (
                        cross_cv([sum(x["two"] for x in block[c]) for c in CODES])
                        if all_codes
                        else None
                    )
                    original = metric[separate].pop((str(a + i), *keys, code))
                    check(m, original, BASE)
                    if ("" if m["cv"] is None else str(round(m["cv"], 6))) != original[
                        "cv"
                    ]:
                        raise ValueError(f"跨股 CV 不符 {price} {seed} {code}")
                    if all_codes or not separate:
                        ref = tail[separate].pop(
                            (price, ("both", "learn")[i], *keys, code)
                        )
                        check(m, ref, BOOK)
                    groups[i, seed, code] = m
                    if all_codes or not separate or code == "600101":
                        market.append(
                            dict(
                                price=price, version=version, seed=seed, code=code, **m
                            )
                        )
        windows = [
            {(c, (s, d)): r for s in SEEDS for (c, d), r in days[a + offset, s].items()}
            for offset in range(2)
        ]
        for code in (*CODES, "all"):
            for field in (
                "no_trade",
                "lower",
                "upper",
                "frozen60",
                "silent60",
                "quoted60",
                "penny60",
            ):
                transitions.append(
                    dict(
                        price=price,
                        code=code,
                        field=field,
                        **matched(*windows, field, code),
                    )
                )
            for version, window in zip(("main", name), windows, strict=True):
                for field in PEAK:
                    c, span, peak = maximal(window, field, code)
                    if span:
                        seed, date = span
                        stress.append(
                            dict(
                                price=price,
                                version=version,
                                scope=code,
                                code=c,
                                seed=seed,
                                date=date,
                                field=field,
                                peak=peak,
                            )
                        )
            for field in TRACK:
                changes = {
                    s: groups[1, s, code][field] - groups[0, s, code][field]
                    for s in SEEDS
                }
                contrasts.append(
                    dict(price=price, code=code, field=field, **paired(changes))
                )
    if any(g for table in (metric, tail) for g in table.values()):
        raise ValueError("分组残留")
    out.mkdir()
    for label, rows in (
        ("market", market),
        ("paired", contrasts),
        ("idle", idle),
        ("daily", daily),
        ("transitions", transitions),
        ("peaks", stress),
    ):
        write(out / f"{label}.csv", rows)
    print(f"通过，{len(daily)} 个股票日，其中全天未成交 {len(idle)} 个", flush=True)


if __name__ == "__main__":
    audit(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3])
