"""逐户关联分钟决策、实报和对手。行情分叉以后只比较频数。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import json
from itertools import zip_longest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r31/retail"))
from retail import SEEDS, CODES, day, stamp, check, parse, write  # noqa: E402


def classify(want, bid, ask, quote, limit):
    check(want and quote > 0 and limit > 0, want, quote, limit)
    check(limit <= quote if want > 0 else limit >= quote, want, quote, limit)

    def crosses(price):
        return 0 < ask <= price if want > 0 else bid >= price

    if not crosses(quote):
        return "rest"
    return "cross" if crosses(limit) else "guard"


def first_difference(before, after):
    for i, (x, y) in enumerate(zip_longest(before, after)):
        if x != y:
            return i
    return None


def read(root, v, a, s):
    quotes = {}
    sent = defaultdict(list)
    arrival = {}
    filled = Counter()
    f = []
    n = []
    path = root / v / f"arm-{a}" / f"{s}.log"
    with path.open() as file:
        for line in file:
            if line.startswith("R31,"):
                r = parse(line)
                if not 16 <= stamp(r.tick) <= 252 or not r.intents:
                    continue
                check((r.tick, r.owner) not in quotes, r)
                quotes[r.tick, r.owner] = r
            elif line.startswith("F31,"):
                f.append(line)
                if '"Submitted"' not in line or '"Retail"' not in line:
                    continue
                _, d, p, j = line.split(",", 3)
                if not 16 <= int(p) <= 252:
                    continue
                x = json.loads(j)["Submitted"]
                sent[(int(d) - 1) * 255 + int(p), int(x["account"])].append(x)
            elif line.startswith("N31,"):
                n.append(line)
                _, t, o, phase, px, side, qty, bid, ask = line.split(",")
                if phase == "Continuous":
                    arrival[int(o)] = (int(t), px, side, int(qty), int(bid), int(ask))
            elif line.startswith("O,"):
                x = line.split(",")
                if x[4] == "B" and x[5] == "R":
                    filled[int(x[13])] += int(x[7])
                if x[4] == "S" and x[6] == "R":
                    filled[int(x[14])] += int(x[7])
    check(quotes.keys() == sent.keys() and f and n, v, a, s, len(quotes), len(sent))
    stats = Counter()
    detail = {}
    for k, r in quotes.items():
        check(len(sent[k]) == r.intents and not r.pending, k, r)
        order = sent[k][0]
        o = order["order"]
        ts, px, side, qty, bid, ask = arrival[o]
        check(
            (ts, px, side, qty, order["code"])
            == (
                r.tick,
                f"Fixed({r.limit})",
                "Buy" if r.want > 0 else "Sell",
                int(order["qty"]),
                r.code,
            ),
            v,
            r,
            order,
            arrival[o],
        )
        kind = classify(r.want, r.bid, r.ask, r.quote, r.limit)
        immediate = filled[o]
        check(0 <= immediate <= qty, r, immediate)
        stats["primary"] += 1
        stats[kind] += 1
        stats[kind + "_active"] += bool(immediate)
        stats[kind + "_shares"] += immediate
        if kind == "guard":
            stats["guard_buy" if r.want > 0 else "guard_sell"] += 1
            stats["guard_cost_candidate"] += int(
                order["motive"]["Retail"]["reason"] in ("TakeProfit", "BreakEvenRelief")
                and 0 < r.bid < r.cost
                and r.want < 0
            )
        if 20_000 <= r.anchor <= 30_000:
            stats["mid_" + kind] += 1
        if day(r.tick) == 1:
            detail[k] = (
                r,
                dict(
                    order=o,
                    quantity=qty,
                    bid_arrival=bid,
                    ask_arrival=ask,
                    active=immediate,
                    kind=kind,
                ),
            )
    # N31 分股票并行写出，同拍按单号比较。F31 保留协调层实际顺序。
    n.sort(key=lambda row: tuple(map(int, row.split(",", 3)[1:3])))
    return dict(version=v, arm=a, seed=s, **stats), detail, f, n


def examples(before, after, a, s):
    info, x, f, n = before
    variant, y, g, m = after
    nf = first_difference(f, g)
    nn = first_difference(n, m)
    summary = dict(
        before=info["version"],
        after=variant["version"],
        arm=a,
        seed=s,
        f31=len(f) if nf is None else nf,
        n31=len(n) if nn is None else nn,
        first=0,
    )
    times = []
    if nf is not None:
        for row in (f, g):
            if nf < len(row):
                _, d, p, _ = row[nf].split(",", 3)
                times.append((int(d) - 1) * 255 + int(p))
    if nn is not None:
        for row in (n, m):
            if nn < len(row):
                times.append(int(row[nn].split(",")[1]))
    if not times:
        return summary, []
    t = min(times)
    summary["first"] = t
    rows = []
    for k in sorted(x.keys() & y.keys()):
        if k[0] != t:
            continue
        r, rx = x[k]
        u, uy = y[k]
        if r.limit == u.limit:
            continue
        # 不把预算、试价或由此产生的选择当成初始条件。
        check(
            r[:19] == u[:19]
            and r.anchor == u.anchor
            and r.score == u.score
            and r.chase == u.chase,
            r,
            u,
        )
        rows.append(
            dict(
                before=info["version"],
                after=variant["version"],
                arm=a,
                seed=s,
                day=day(t),
                tick=stamp(t),
                owner=r.owner,
                code=CODES[r.code],
                reason=r.reason,
                want=r.want,
                held=r.held,
                cost=r.cost,
                bid=r.bid,
                ask=r.ask,
                reference=r.anchor,
                chase=r.chase,
                **{
                    side + "_" + key: value
                    for side, row, details in (("old", r, rx), ("new", u, uy))
                    for key, value in {
                        **details,
                        "budget": row.budget,
                        "take": row.take,
                        "quote": row.quote,
                        "limit": row.limit,
                    }.items()
                },
            )
        )
    return summary, rows


def run(job):
    root, a, s = job
    base = read(root, "base", a, s)
    guard = read(root, "guard", a, s)
    retail = read(root, "retail_bp", a, s)
    first, one = examples(base, guard, a, s)
    second, two = examples(guard, retail, a, s)
    return [base[0], guard[0], retail[0]], [first, second], one + two


if __name__ == "__main__":
    root, out = map(Path, sys.argv[1:])
    print("14 路复核散户主单和第一处分歧", flush=True)
    with ProcessPoolExecutor(14) as pool:
        rows = list(pool.map(run, [(root, a, s) for a in [16, 316] for s in SEEDS]))
    out.mkdir()
    for i, name in enumerate(["primary", "prefix", "examples"]):
        write(out, name + ".csv", [r for row in rows for r in row[i]])
