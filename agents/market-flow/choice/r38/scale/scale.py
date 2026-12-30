"""R38 人数阶梯。每局按实际账户编号、流通股、逐笔和分时对账，首日单独配对。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r35.lab.measure import amplitude, percentiles, require, spread
from recount import CODES, HEADER, decode, liquidity, motion, verify_prints, write

SEEDS = (536622037, 1397048164, 1280031652)
FLOAT = {
    "600101": 3571428571,
    "002156": 2047531993,
    "300260": 611413043,
    "600610": 847682119,
    "000812": 842105263,
}
CASH = {16: 200000000, 316: 5298013245}
COUNTS = "two zero both missing_bid missing_ask frozen60 no_trade jump100 pairs active active_buy active_sell B_R S_R B_T S_T B_P S_P B_H S_H new_R new_P new_T new_H qty".split()


def float_for(code, size):
    require(size in ("web", "small"), size)
    return FLOAT[code] if size == "web" else (FLOAT[code] + 20) // 40


def parse(lines, seed, arm, n, size, days):
    def owner(m, i):
        require(
            (m == "R" and 1 <= i <= n)
            or (m in ("P", "T") and n < i <= n + 25)
            or (m == "H" and n + 25 < i <= n + 31),
            m,
            i,
            n,
        )

    orders = defaultdict(Counter)
    fills = defaultdict(list)
    cash = None
    for line in lines:
        if line.startswith("S38,"):
            _, s, a, count, med, value, v = line.strip().split(",")
            require(
                cash is None
                and (int(s), int(a), int(count), int(med), v)
                == (seed, arm, n, CASH[arm], size),
                line,
            )
            cash = int(value)
        if not line.startswith("O,"):
            continue
        _, d, t, i, k, rest = line.split(",", 5)
        d, t, i = map(int, (d, t, i))
        require(1 <= d <= days and 0 <= i < len(CODES) and 1 <= t <= 255, line)
        if k == "N":
            m, side, q, account = rest.split(",")
            owner(m, int(account))
            require(side in ("B", "S") and int(q) > 0, line)
            if 16 <= t <= 252:
                orders[d, i]["new_" + m] += 1
        else:
            _, _, p = decode(line)
            owner(p[2], p[5])
            owner(p[3], p[6])
            fills[d, i, t].append(p)
    require(cash is not None and cash > 0, seed, arm, n, size)
    return cash, orders, fills


def changes(events):
    last = None
    for tick, price in events:
        if 16 <= tick <= 252:
            if last is not None and not last[0] < 136 <= tick:
                yield 10000 * (price - last[1]) / last[1]
            last = tick, price


def measure(rows, events, bar):
    n = liquidity(rows)
    n.update(motion(events))
    ps = [p[9] for p in events]
    n["qty"] = sum(p[4] for p in events)
    n["no_trade"] = int(not ps)
    prev = bar["prev"]
    daily = amplitude(ps, prev) if ps else 0
    expected = (max(ps), min(ps), ps[-1]) if ps else (prev,) * 3
    require(
        not n["own"]
        and n["qty"] == bar["qty"]
        and expected == (bar["high"], bar["low"], bar["close"]),
        bar,
    )
    mins = defaultdict(list)
    for p in events:
        if 16 <= p[0] <= 252:
            mins[p[0]].append(p[9])
    levels = [spread(b, a) for _, b, a, *_ in rows if b and a]
    deltas = list(changes((p[0], p[9]) for p in events))
    require(
        len(levels) == n["both"]
        and n["zero"] == 237 - len(mins)
        and n["jump100"] == sum(abs(x) >= 100 for x in deltas)
        and n["pairs"] == len(deltas),
        bar,
    )
    return (
        n,
        daily,
        [amplitude(v, prev) for v in mins.values()],
        levels,
        min(deltas, default=None),
    )


def collect(days):
    n = Counter()
    for day in days:
        n.update(day[0])
    minutes = 237 * len(days)
    return dict(
        minutes=minutes,
        zero_pct=100 * n["zero"] / minutes,
        **{k: n[k] for k in COUNTS},
        day_all_p50=percentiles(d[1] for d in days)[0],
        minute_p90=percentiles(x for d in days for x in d[2])[1],
        spread_p50=percentiles(x for d in days for x in d[3])[0],
        drop_bp=min(
            (d[4] for d in days if d[4] is not None and d[4] < 0), default=None
        ),
    )


def read(job):
    root, arm, n, size, seed = job
    full = n == 20000
    days = 1 if full else 3
    stem = (
        root
        / "ladder"
        / ("web" if full else "core")
        / ("web" if size == "web" else str(n))
        / f"arm-{arm}"
        / str(seed)
    )
    if n == 500:
        ref = root.parent / "astra-r37"
        if seed == SEEDS[0]:
            ref = ref / "confirm"
        ref = ref / "combo" / f"arm-{arm}" / str(seed)
        for ext in (".csv", ".minute"):
            require(
                ref.with_suffix(ext)
                .read_bytes()
                .startswith(stem.with_suffix(ext).read_bytes()),
                "与 R37 前缀不符",
                stem,
                ext,
            )
    with stem.with_suffix(".log").open() as f:
        cash, orders, fills = parse(f, seed, arm, n, size, days)
    with stem.with_suffix(".csv").open() as f:
        bars = list(csv.DictReader(f))
    dates = sorted({r["date"] for r in bars})
    require(len(dates) == days and len(bars) == days * len(CODES), stem)
    daily = {}
    for r in bars:
        k = dates.index(r["date"]) + 1, CODES.index(r["code"])
        require(
            int(r["seed"]) == seed
            and int(r["float"]) == float_for(r["code"], size)
            and k not in daily,
            stem,
            k,
        )
        daily[k] = {f: int(r[f]) for f in ("prev", "qty", "high", "low", "close")}
    ticks = defaultdict(list)
    trades = defaultdict(list)
    last = Counter()
    with stem.with_suffix(".minute").open() as f:
        reader = csv.reader(f)
        require(next(reader) == HEADER, stem)
        for d, date, c, t, prev, px, q, amt, b, a, own, buy, sell in reader:
            d, t, q, buy, sell = map(int, (d, t, q, buy, sell))
            i = CODES.index(c)
            k = d, i
            require(
                t == last[k] + 1
                and dates[d - 1] == date
                and int(prev) == daily[k]["prev"],
                stem,
                k,
                t,
            )
            last[k] = t
            batch = fills.pop((d, i, t), [])
            verify_prints(
                batch, (int(px) if px else 0, q, int(amt), int(own), buy, sell)
            )
            trades[k].extend(batch)
            if 16 <= t <= 252:
                ticks[k].append(
                    (t, int(b) if b else None, int(a) if a else None, q, buy, sell)
                )
    require(not fills and all(last[k] == 255 for k in daily), stem)
    report = {}
    for k, bar in daily.items():
        stats = measure(ticks[k], trades[k], bar)
        stats[0].update(orders[k])
        report[k] = stats
    return (arm, n, size, seed), (cash, report)


def summarize(root, out):
    groups = [
        (500, "small"),
        (2000, "small"),
        (5000, "small"),
        (20000, "small"),
        (20000, "web"),
    ]
    jobs = [(root, a, n, s, z) for a, (n, s), z in product(CASH, groups, SEEDS)]
    print(f"12 进程逐笔对账 {len(jobs)} 局", flush=True)
    with ProcessPoolExecutor(12) as pool:
        data = dict(pool.map(read, jobs))
    market, seeds, stocks = [], [], []
    for arm, (n, size), days in product(CASH, groups, (1, 3)):
        if n == 20000 and days > 1:
            continue
        base = dict(arm=arm, retail=n, size=size, days=days)
        samples = []
        balances = []
        for seed in SEEDS:
            cash, report = data[arm, n, size, seed]
            if size == "web":
                require(cash == data[arm, n, "small", seed][0], arm, n, seed)
            rows = [x for (d, i), x in report.items() if d <= days]
            require(len(rows) == days * len(CODES), base, seed)
            seeds.append(dict(**base, seed=seed, cash_cents=cash, **collect(rows)))
            samples.extend(rows)
            balances.append(cash)
        market.append(
            dict(
                **base,
                cash_yuan=mean(balances) / 100 / n,
                cash_total_yuan=mean(balances) / 100,
                **collect(samples),
            )
        )
        for i, c in enumerate(CODES):
            subset = [
                data[arm, n, size, z][1][d, i]
                for z, d in product(SEEDS, range(1, days + 1))
            ]
            stocks.append(
                dict(**base, code=c, float_shares=float_for(c, size), **collect(subset))
            )
    out.mkdir(parents=True, exist_ok=True)
    for name, rows in [("market", market), ("seeds", seeds), ("stocks", stocks)]:
        write(out / f"{name}.csv", rows)


if __name__ == "__main__":
    summarize(*map(Path, sys.argv[1:]))
