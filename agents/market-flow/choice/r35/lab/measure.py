"""每一个波动样本都来自逐笔实成。独立对账分钟、日表、同户、会计尺度及开关底稿。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r31.lab import market as m
from r34.lab.compare import trace
from recount import CODES, scan, decode

ARMS = (
    "base",
    "bp_offset",
    "retail_2x",
    "combo",
    "guard",
    "retail_bp",
    "t_bp",
    "hot_bp",
    "carry",
    "cage_base",
    "cage_combo",
    "bp4",
    "bp10",
    "wide4",
    "wide10",
    "cage_bp10",
    "cage_wide10",
)
COLS = "zero two missing_bid frozen60 no_trade jump100 pairs both one silent60 quoted60 upper lower sweeps sweep100 active B_R S_R B_P S_P B_T S_T B_H S_H".split()


def require(ok, *details):
    if not ok:
        raise ValueError(details)


def amplitude(prices, prev):
    require(prev > 0 and all(x > 0 for x in prices), prev, prices)
    return 10000 * (max(prices) - min(prices)) / prev if prices else None


def spread(bid, ask):
    if bid is None or ask is None:
        return None
    require(0 < bid < ask, bid, ask)
    return 20000 * (ask - bid) / (ask + bid)


def gaps(events):
    last = None
    t0 = 0
    out = []
    for t, p in events:
        require(t >= t0 and p > 0 and (16 <= t <= 252 or t in (10, 255)), t, p)
        if last and 16 <= t <= 252 and t0 >= 16 and not t0 < 136 <= t:
            out.append(10000 * abs(p - last) / last)
        t0, last = t, p
    return out


def percentiles(xs):
    v = sorted(xs)
    if not v:
        return None, None, None
    return median(v), v[(90 * len(v) - 1) // 100], v[(99 * len(v) - 1) // 100]


def streaks(zero):
    runs = []
    last = 0
    for t in zero:
        require(last < t and 16 <= t <= 252, t, last)
        if t == last + 1 and t != 136:
            runs[-1] += 1
        else:
            runs.append(1)
        last = t
    return runs


def read(job):
    root, v, a, s = job
    path = root / v / f"arm-{a}" / str(s)
    if v == "combo":
        ref = root / "control" / f"arm-{a}" / str(s)
        m.check_replay(path, ref)
        with path.with_suffix(".log").open() as f, ref.with_suffix(".log").open() as g:
            require(trace(f) == trace(g), path)
    if v == "base":
        ref = root.parent / "astra-r34/personal" / f"arm-{a}" / str(s)
        m.check_replay(path, ref)
        with path.with_suffix(".log").open() as f, ref.with_suffix(".log").open() as g:
            x, fills = trace(f)
            require(fills and (x, fills) == trace(g), path)
    facts, stats = m.verify(path.with_suffix(".log"))
    _, rows = scan((root / v, a, s))
    events = defaultdict(list)
    levels = defaultdict(list)
    zero = defaultdict(list)
    prev = {}
    with path.with_suffix(".log").open() as f:
        for line in f:
            if not line.startswith("O,") or line.split(",", 5)[4] == "N":
                continue
            d, i, p = decode(line)
            events[d, CODES[i]].append((p[0], p[9]))
    with path.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            t = int(r["tick"])
            if not 16 <= t <= 252:
                continue
            k = int(r["day"]), r["code"]
            if int(r["qty"]) == 0:
                zero[k].append(t)
            px = spread(*[int(r[x]) if r[x] else None for x in ("bid", "ask")])
            if px is not None:
                levels[k].append(px)
            prev[k] = int(r["prev"])
    data = {}
    with path.with_suffix(".csv").open() as f:
        for b in csv.DictReader(f):
            data[b["date"], b["code"]] = b
    days = sorted({dt for dt, c in data})
    packed = {}
    for (dt, c), r in data.items():
        k = days.index(dt) + 1, c
        n = rows[c, dt]
        ps = [x[1] for x in events[k]]
        minutes = defaultdict(list)
        for t, p in events[k]:
            if 16 <= t <= 252:
                minutes[t].append(p)
        prev_close = prev[k]
        require(
            not n["own"]
            and len(zero[k]) == n["zero"] == 237 - len(minutes)
            and n["both"] == len(levels[k]),
            v,
            s,
            k,
        )
        if ps:
            require(
                (min(ps), max(ps), ps[-1])
                == tuple(int(r[f]) for f in ("low", "high", "close")),
                v,
                k,
            )
        else:
            require(n["no_trade"] and int(r["close"]) == prev_close, v, k)
        jumps = gaps(events[k])
        require(
            n["jump100"] == sum(x >= 100 for x in jumps) and len(jumps) == n["pairs"],
            v,
            s,
            k,
        )
        mins = [amplitude(p, prev_close) for p in minutes.values()]
        daily = amplitude(ps, prev_close)
        packed[k] = (
            Counter({f: n[f] for f in COLS}),
            dict(
                minute=mins,
                day=[daily] if ps else [],
                spread=levels[k],
                jump=jumps,
                quiet=streaks(zero[k]),
                move=[x for x in mins if x > 0],
                printed=[x for x in jumps if x > 0],
            ),
            prev_close,
        )
    require(len(packed) == 125, v, s)
    return (v, a, s), facts, stats, packed


def summary(entries):
    n = Counter()
    vectors = defaultdict(list)
    for counts, vs, _ in entries:
        n.update(counts)
        for k, x in vs.items():
            vectors[k].extend(x)
    denom = len(entries) * 237
    require(len(entries) > 0 and sum(vectors["quiet"]) == n["zero"], len(entries), n)
    vectors["minute_all"] = vectors["minute"] + [0] * n["zero"]
    vectors["day_all"] = vectors["day"] + [0] * n["no_trade"]
    out = dict(
        days=len(entries),
        minutes=denom,
        zero_pct=round(n["zero"] * 100 / denom, 4),
        **n,
    )
    out["moving_pct"] = round(len(vectors["move"]) * 100 / denom, 4)
    out["quiet15"] = sum(x >= 15 for x in vectors["quiet"])
    out["quiet_max"] = max(vectors["quiet"], default=0)
    for k, vs in vectors.items():
        out[k + "_n"] = len(vs)
        for q, value in zip((50, 90, 99), percentiles(vs), strict=True):
            out[f"{k}_p{q}"] = round(value, 5) if value is not None else None
    return out


def main(root, out, versions):
    out.mkdir()
    jobs = [(root, v, a, s) for v in versions for a in (16, 316) for s in m.SEEDS]
    print(len(jobs), "局，14 路核对真实成交与同尺度财报", flush=True)
    facts = {}
    markets = []
    seed_rows = []
    names = []
    checks = []
    paths = []
    with ProcessPoolExecutor(14) as pool:
        group = {}
        for (v, a, s), reports, n, packed in pool.map(read, jobs):
            if a == 316:
                m.compare_reports(facts[v, 16, s], reports)
            if v != "base":
                require(facts["base", a, s] == reports, v, a, s)
            facts[v, a, s] = reports
            checks.append(dict(version=v, arm=a, seed=s, **n))
            group[s] = packed
            seed_rows.append(
                dict(version=v, arm=a, seed=s, **summary(list(packed.values())))
            )
            for (d, c), entry in packed.items():
                paths.append(
                    dict(
                        version=v,
                        arm=a,
                        seed=s,
                        day=d,
                        code=c,
                        prev=entry[2],
                        **summary([entry]),
                    )
                )
            if s != m.SEEDS[-1]:
                continue
            require(len(group) == 7, v, a)
            rows = [r for sample in group.values() for r in sample.values()]
            main_row = dict(version=v, arm=a, **summary(rows))
            markets.append(main_row)
            print(
                v,
                a,
                *[
                    main_row[k]
                    for k in "zero_pct two missing_bid frozen60 no_trade minute_p50 minute_p90 day_all_p50 spread_p50 jump100".split()
                ],
                flush=True,
            )
            for c in CODES:
                stock = [
                    r
                    for sample in group.values()
                    for (_, code), r in sample.items()
                    if code == c
                ]
                names.append(dict(version=v, arm=a, code=c, **summary(stock)))
            bucket = [r for r in rows if 20000 <= r[2] <= 30000]
            if bucket:
                names.append(dict(version=v, arm=a, code="200-300", **summary(bucket)))
            group.clear()
    for label, items in (
        ("market", markets),
        ("seeds", seed_rows),
        ("stocks", names),
        ("checks", checks),
        ("daily", paths),
    ):
        m.write(out / (label + ".csv"), items)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:] or ARMS)
