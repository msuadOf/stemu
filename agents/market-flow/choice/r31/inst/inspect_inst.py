"""机构复核。复用 R30 的开局独立抽样、仓位交割和分钟对账。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import json
import sys

P = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(P / "r30" / d) for d in ("trend", "stats")]
from cycles import recover  # noqa: E402
from detail import blend, log_rows, trend  # noqa: E402
from flow import CODES, unique  # noqa: E402
from full import episode_status  # noqa: E402
from recount import scan  # noqa: E402
from roster import read, stats, write, STYLES  # noqa: E402

SEEDS = (7, 13, 89, 503, 2001, 2004, 2018)
VERSIONS = ("base", "trend", "review")


def check(ok, *why):
    if not ok:
        raise ValueError(why)


def prefix(base, review):
    # 用协调端按序写出的 F31 及候选 IC31 复核。分股并行的 N31 日志跨股写出顺序不固定。
    def stream(log):
        return (line for line in log if line.startswith((b"F31,", b"IC31,")))

    for n, (a, b) in enumerate(zip(stream(base), stream(review), strict=True), 1):
        if a.startswith(b"IC31,"):
            check(a.endswith(b",0\n") and b == a[:-2] + b"1\n", n, a, b)
            if a.endswith(b",1,0\n"):
                return int(a.split(b",", 2)[1]), n
        else:
            check(a == b, n, a, b)
    raise ValueError("未找到首次复核")


def split_cycle(e):
    start, end = e["exit_tick"], e["entry_tick"]
    check(0 < start <= 6375 and (not end or start < end <= 6375), e)
    return int(start <= 6120), int(start <= 6120 and 0 < end <= start + 255)


def reverse(values, weights, short, long, score, threshold):
    # 仅对真实五日顺势的四类风格进行同拍反事实，不修改其他输入。
    check(
        sum(weights) == 10000
        and blend(values, weights) == score
        and values[1] == trend(short, long),
        values,
        weights,
        short,
        long,
        score,
    )
    other = blend(
        [values[0], trend(short, None if long is None else -long), *values[2:]], weights
    )
    if score is None:
        check(other is None, other)
        return 0, 0, 0, 0
    return tuple(
        map(
            int,
            (
                score < threshold <= other,
                other < threshold <= score,
                score > -threshold >= other,
                other > -threshold >= score,
            ),
        )
    )


def confirmation(r, prior):
    buy = r["side"] == "Buy"
    target, old, q = r["target"], r["old"], r["qty"]
    check(
        r["side"] in ("Buy", "Sell")
        and 0 < q <= r["depth"]
        and r["score"] * (1 if buy else -1) > 0,
        r,
    )
    check(
        target > 0
        and r["price"] == target + (-1 if buy else 1)
        and (target <= r["guard"] if buy else target >= r["guard"]),
        r,
    )
    changed = (
        not old
        or (old == target and r["size"] < q)
        or (target < old if buy else target > old)
    )
    ready = (
        changed
        and r["tick"] - r["start"] >= 5
        and prior is not None
        and prior[1] == r["order"]
        and r["start"] < prior[0] < r["tick"]
    )
    check(r["better"] == int(changed) and r["ready"] == int(ready), r, prior)
    return ready


def next_order(r, orders):
    return min(
        (
            o
            for o in orders
            if o["tick"] > r["tick"]
            and all(o[k] == r[k] for k in ("owner", "plan", "stock", "side"))
        ),
        key=lambda o: o["tick"],
        default=None,
    )


def score_paths(path, arm):
    data = defaultdict(Counter)
    plans, signals, paths = log_rows(path)
    for key, (style, score, ready, cut) in plans.items():
        if style == "ActiveTrader":
            continue
        values, w, _ = signals[key]
        short, long, *_ = paths[key]
        score = None if score == "insufficient" else score
        gain, lose, new_sell, lose_sell = reverse(values, w, short, long, score, cut)
        check(ready in ("missing", "ready"), key)
        data[arm, style, ready].update(
            observations=1,
            trend_weighted=int(w[1] > 0),
            valid_five=int(long is not None),
            strong=int(score is not None and score >= cut),
            gain=gain,
            lose=lose,
            gain_sell=new_sell,
            lose_sell=lose_sell,
            negative=int(values[0] == -10000),
            positive=int(values[0] == 10000),
        )
    return data


def fact(line, orders, series):
    _, day, tick, body = line.split(",", 3)
    absolute = (int(day) - 1) * 255 + int(tick)
    if body.startswith('{"Submitted"') and '"InstitutionPlan"' not in body:
        return
    ((tag, r),) = json.loads(body).items()
    q = int(r["qty"])
    if tag == "Execution":
        for side, k in (("Buy", "taker"), ("Sell", "maker")):
            if r[k] in orders:
                o = orders[r[k]]
                check(
                    not o["end"] and o["side"] == side and o["stock"] == r["code"], r, o
                )
                o["filled"] += q
                check(o["filled"] <= o["qty"], r, o)
                if r["side"] == side:
                    check(o["tick"] == absolute, r, o)
                    o["active"] += q
                    o["prices"].add(int(r["price_cents"]))
        return
    key = r["order"]
    if tag == "Submitted":
        owner = int(r["account"])
        check(owner == int(r["plan"]["owner"]), r)
        record = dict(
            tick=absolute,
            stock=r["code"],
            owner=owner,
            plan=int(r["plan"]["sequence"]),
            side=r["side"],
            qty=q,
            filled=0,
            active=0,
            prices=set(),
            end=0,
            reason=None,
        )
        unique(orders, key, record)
        series[owner, record["plan"]].append(record)
    elif tag == "Terminated":
        if key in orders:
            o = orders[key]
            check(
                o["qty"] - o["filled"] == q
                and not o["end"]
                and o["owner"] == int(r["account"])
                and o["stock"] == r["code"],
                o,
                r,
            )
            o.update(end=absolute, reason=r["reason"])
    else:
        raise ValueError(tag)


FIELDS = "tick stock owner plan order side price target qty start old size depth guard score better ready enabled".split()


def check_submissions(orders, expected):
    D = ("tick", "stock", "owner", "qty", "side")
    actual = [tuple(o[k] for k in D) for o in orders]
    check(
        Counter(actual) == Counter(expected),
        "方向申报与逐笔不符",
        len(actual),
        len(expected),
    )


def verify_queue(r, o, prices):
    check(
        o["tick"] <= r["start"] < r["tick"]
        and prices.get(r["order"]) == r["price"]
        and all(o[k] == r[k] for k in ("stock", "owner", "plan", "side", "qty")),
        r,
        o,
    )


def inspect(path, v, arm, seed):
    orders, series, visits, avail = {}, defaultdict(list), {}, {}
    proposals, submitted, prices = [], [], {}
    counts = defaultdict(Counter)
    with path.open() as f:
        for line in f:
            if line.startswith("F31,"):
                fact(line, orders, series)
            elif line.startswith("K31,"):
                _, key, px, down, up = line.rstrip().split(",")
                check(int(down) <= int(px) <= int(up), line)
                unique(prices, int(key), int(px))
            elif line.startswith("O,"):
                _, d, t, i, tag, *parts = line.rstrip().split(",")
                if tag == "N" and parts[0] in ("P", "T"):
                    source, side, q, owner = parts
                    owner = int(owner)
                    check(owner in range(501, 526) and side in ("B", "S"), line)
                    c = counts[v, arm, CODES[int(i)]]
                    active = STYLES[(owner - 501) % 5] == "ActiveTrader"
                    c[source + "_" + ("fast" if active else "other") + "_" + side] += 1
                    if source == "P":
                        submitted.append(
                            (
                                255 * (int(d) - 1) + int(t),
                                int(i),
                                owner,
                                int(q),
                                "Buy" if side == "B" else "Sell",
                            )
                        )
            elif line.startswith("P29,"):
                _, t, i, o, style, score, ready, threshold, held, side, status, live = (
                    line.rstrip().split(",")
                )
                t, i, o = map(int, (t, i, o))
                if not 16 <= (t - 1) % 255 + 1 <= 252:
                    continue
                visits[o, i] = (t, visits.get((o, i), (None, None))[0])
                c = counts[v, arm, CODES[i]]
                c["skips"] += int(live == "1" and status == "active")
                if (
                    status == "active"
                    and live == "1"
                    and seed == 503
                    and (t - 1) // 255 == 10
                ):
                    c["sample_skips"] += 1
                if ready == "missing":
                    c["missing"] += 1
                    c["missing_buy"] += int(
                        score not in ("outside", "insufficient")
                        and int(score) >= int(threshold)
                    )
                    c["missing_sell"] += int(
                        score not in ("outside", "insufficient")
                        and int(score) <= -int(threshold)
                    )
                    c["missing_plan"] += int(side != "none")
            elif line.startswith("IC31,"):
                r = {
                    k: (x if k == "side" else int(x))
                    for k, x in zip(FIELDS, line.rstrip().split(",")[1:], strict=True)
                }
                key = r["owner"], r["stock"]
                tick, prev = visits[key]
                check(tick == r["tick"] and r["enabled"] == int(v == "review"), r)
                old = avail.get(key)
                confirmation(r, old if old and old[0] == prev else None)
                if r["better"]:
                    avail[key] = (tick, r["order"])
                proposals.append(r)
    check(
        orders and all(o["end"] or o["filled"] == o["qty"] for o in orders.values()),
        path,
    )
    check_submissions(orders.values(), submitted)
    selected = set()
    for r in proposals:
        o = orders[r["order"]]
        verify_queue(r, o, prices)
        c = counts[v, arm, CODES[r["stock"]]]
        c.update(eligible=1, better=r["better"], confirmed=r["ready"])
        if not r["ready"] or r["order"] in selected:
            continue
        selected.add(r["order"])
        c["unique"] += 1
        if not r["enabled"]:
            continue
        check(
            o["end"] == r["tick"] and o["reason"] == "Voluntary" and not o["filled"],
            o,
            r,
        )
        c["cancel"] += 1
        c[
            "appear"
            if not r["old"]
            else "cover"
            if r["old"] == r["target"]
            else "improve"
        ] += 1
        c["cancel_" + r["side"]] += 1
        if seed == 503 and (r["tick"] - 1) // 255 == 10:
            c["sample_cancel"] += 1
        nxt = next_order(r, series[r["owner"], r["plan"]])
        if nxt and (nxt["tick"] - 1) // 255 == (r["tick"] - 1) // 255:
            c.update(
                reissued=1,
                active=int(nxt["active"] > 0),
                filled=int(nxt["filled"] > 0),
                sweep=int(len(nxt["prices"]) > 1),
                wait=nxt["tick"] - r["tick"],
            )
            c["active_" + r["side"]] += int(nxt["active"] > 0)
    check(
        len(selected) == sum(r["ready"] for r in proposals) or v != "review",
        "同一订单重复触发",
    )
    return counts


def job(task):
    root, v, arm, seed = task
    path = root / v / f"arm-{arm}" / f"{seed}.log"
    if (v, arm, seed) == ("review", 316, 503):
        with (root / "base/arm-316/503.log").open("rb") as f, path.open("rb") as g:
            first, n = prefix(f, g)
            check(first == 2571, first, n)
            print("高价 503 首次复核拍及前缀行数", first, n, flush=True)
    roster = read(path, seed, int(v == "trend"))
    rows, events, n = recover(
        path, seed, "trend" if v == "trend" else "base", arm, True
    )
    starts = {(r["owner"], r["code"]): r["start"] for r in rows}
    exit_counts = defaultdict(Counter)
    for record in rows:
        family = "loss" if record["code"] in ("300260", "600101") else "other"
        c = exit_counts[v, arm, record["style"], family]
        c["people_stocks"] += 1
        c["ever_exited"] += int(record["exits"] > 0)
        c["held_end"] += int(record["end"] > 0)
        c["pause_over_line"] += record.get("gate_pressure", 0)
    for e in events:
        group = "loss" if e["code"] in ("300260", "600101") else "other"
        c = exit_counts[v, arm, e["style"], group]
        full, day = split_cycle(e)
        c.update(
            exits=1,
            full_day=full,
            within_255=day,
            observations=e["observations"],
            strong=e["strong"],
            previous=int(0 < e["order_tick"] <= e["exit_tick"]),
            post_exit=int(e["order_tick"] > e["exit_tick"]),
        )
        c[episode_status(e)] += 1
    _, days = scan((root / v, arm, seed))
    check(len(days) == 125, days.keys())
    market = Counter(
        {
            key: sum(d[key] for d in days.values())
            for key in "two no_trade frozen60 lower upper own missing_bid sweeps sweep5 jump100".split()
        }
    )
    market["checked"] = n
    market["zero101"] = sum(
        d["no_trade"] for (code, _), d in days.items() if code == "600101"
    )
    market["two101"] = sum(
        d["two"] for (code, _), d in days.items() if code == "600101"
    )
    active = stats([r for r in roster if r["style"] == "ActiveTrader"])
    factors = score_paths(path, arm) if v == "base" else {}
    counters = inspect(path, v, arm, seed)
    return starts, (
        exit_counts,
        counters,
        factors,
        {(v, arm): market},
        {(v, arm, seed): Counter({**market, **active})},
    )


def tables(out, headers, groups):
    out.mkdir()
    for (name, keys), data in zip(headers, groups, strict=True):
        names = sorted({k for record in data.values() for k in record})
        write(
            out / (name + ".csv"),
            [
                dict(
                    zip(keys.split(), k, strict=True),
                    **{col: data[k][col] for col in names},
                )
                for k in sorted(data)
            ],
        )


def main(root, out):
    jobs = [(root, v, a, s) for v in VERSIONS for a in (16, 316) for s in SEEDS]
    print(f"12 路核查 {len(jobs)} 局", flush=True)
    headers = [
        ("cycles", "version arm style group"),
        ("recheck", "version arm code"),
        ("signals", "arm style valuation"),
        ("market", "version arm"),
        ("seeds", "version arm seed"),
    ]
    groups = [defaultdict(Counter) for _ in headers]
    opening = {}
    with ProcessPoolExecutor(12) as pool:
        for task, (starts, rows) in zip(jobs, pool.map(job, jobs), strict=True):
            _, v, a, s = task
            check(opening.setdefault((a, s), starts) == starts, task)
            for total, subset in zip(groups, rows, strict=True):
                for k, c in subset.items():
                    total[k].update(c)
            print(v, a, s, "通过", flush=True)
    tables(out, headers, groups)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
