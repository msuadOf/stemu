"""R31 review 原价逐笔核对。保留决策时序，不跨分叉按订单号匹配后续不同委托。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

PREV = Path(__file__).resolve().parents[2] / "r31"
sys.path.insert(0, str(PREV / "inst"))
from inspect_inst import (  # noqa: E402
    CODES,
    FIELDS,
    SEEDS,
    check,
    fact,
    next_order,
    prefix,
    verify_queue,
    write,
)
from recount import decode, motion  # noqa: E402


def jumps(fills, replacements):
    prev = None
    result = []
    for index, x in enumerate(fills):
        check(x[5] != x[6], "发现同户成交，需核实意图", x)
        if x[1] == "A":
            continue
        side = int(x[1] == "S")
        active = x[10 + side]
        if (
            prev is not None
            and (prev[0] < 136) == (x[0] < 136)
            and abs(x[9] - prev[9]) * 100 >= prev[9]
        ):
            result.append(
                dict(
                    index=index,
                    t=x[0],
                    gap=x[0] - prev[0],
                    prior=prev[9],
                    price=x[9],
                    cent=int(abs(x[9] - prev[9]) == 1),
                    move="down" if x[9] < prev[9] else "up",
                    side=x[1],
                    role=x[2 + side],
                    aggressor=x[5 + side],
                    qty=x[4],
                    order=active,
                    turn=int(x[1] != prev[1]),
                    sweep=int(active == prev[10 + int(prev[1] == "S")]),
                    direct=int(active in replacements),
                    touch=int(bool(replacements.intersection(prev[10:] + x[10:]))),
                )
            )
        prev = x
    return result


def same_quotes(item, previous, current):
    # 仅比较两笔执行前的最佳价，间隔内的挂撤和数量变化不作假设。
    b, a = current
    return bool(
        item["turn"]
        and a is not None
        and b is not None
        and previous == current
        and {int(b), int(a)} == {item["prior"], item["price"]}
    )


def execution(line):
    _, d, t, body = line.split(",", 3)
    r = json.loads(body)["Execution"]
    k = (int(d), r["code"])
    before = r["before"]
    return (
        k,
        (
            int(t),
            {None: "A", "Buy": "B", "Sell": "S"}[r["side"]],
            int(r["qty"]),
            int(r["price_cents"]),
            r["taker"],
            r["maker"],
        ),
        (before["bid_cents"], before["ask_cents"]),
    )


def audit(job):
    source, v, seed = job
    path = source / v / "arm-16" / f"{seed}.log"
    orders, series, prices = {}, defaultdict(list), {}
    books, prints = defaultdict(list), defaultdict(list)
    requests = []
    with path.open() as f:
        for line in f:
            if line.startswith("F31,"):
                fact(line, orders, series)
                if '"Execution":' in line:
                    k, vals, book = execution(line)
                    books[k].append((vals, book))
            elif line.startswith("K31,"):
                _, key, price, *_ = line.split(",")
                prices[int(key)] = int(price)
            elif line.startswith("IC31,") and line.endswith(",1,1\n"):
                check(v == "review", line)
                requests.append(
                    {
                        k: (a if k == "side" else int(a))
                        for k, a in zip(
                            FIELDS, line.strip().split(",")[1:], strict=True
                        )
                    }
                )
            elif line.startswith("O,") and line.split(",", 5)[4] != "N":
                d, i, x = decode(line)
                prints[d, i].append(x)
    replacements = set()
    tickets = []
    first = {}
    if requests:
        with (
            (source / "base" / "arm-16" / f"{seed}.log").open("rb") as f,
            path.open("rb") as g,
        ):
            start, n = prefix(f, g)
            check(requests[0]["tick"] == start, start)
    ids = {id(o): k for k, o in orders.items()}
    for r in requests:
        old = orders[r["order"]]
        verify_queue(r, old, prices)
        check(
            old["end"] == r["tick"]
            and old["reason"] == "Voluntary"
            and old["filled"] == 0,
            r,
        )
        new = next_order(r, series[old["owner"], old["plan"]])
        day, tick = divmod(r["tick"] - 1, 255)
        check(new and new["filled"] and (new["tick"] - 1) // 255 == day, r, new)
        key = ids[id(new)]
        check(key not in replacements, key)
        replacements.add(key)
        tickets.append(
            dict(
                seed=seed,
                day=day + 1,
                code=CODES[old["stock"]],
                owner=r["owner"],
                plan=r["plan"],
                side=r["side"],
                cancel=tick + 1,
                old=r["order"],
                old_price=r["price"],
                old_qty=r["qty"],
                new_tick=new["tick"] - day * 255,
                new=key,
                new_price=prices[key],
                qty=new["qty"],
                filled=new["filled"],
                active=new["active"],
                levels=len(new["prices"]),
            )
        )
    if requests:
        first = dict(tick=start, common=n, old=requests[0]["order"])
    details = []
    raw = Counter()
    check(prints.keys() == books.keys(), path)
    for (d, i), rows in sorted(prints.items()):
        snapshots = []
        for x, (ids_, bk) in zip(rows, books[d, i], strict=True):
            check(ids_ == (x[0], x[1], x[4], *x[9:]), ids_, x)
            snapshots.append(bk)
        raw.update(motion(rows))
        for item in jumps(rows, replacements):
            j = item.pop("index")
            fixed = same_quotes(item, snapshots[j - 1], snapshots[j])
            details.append(
                dict(
                    version=v,
                    seed=seed,
                    day=d,
                    code=CODES[i],
                    **item,
                    static_cross=int(fixed),
                )
            )
    check(raw["jump100"] == len(details), raw)
    # 留下第一处分叉的旧单去向。不能用后续相同订单号来推断同一张委托。
    return tickets, details, first, orders if v == "base" else {}, raw


def main(source, out):
    jobs = [(source, v, s) for s in SEEDS for v in ("base", "review")]
    print("14 路核实原价七种子成交与撤单", flush=True)
    with (PREV / "results/market.csv").open() as f:
        expected = {
            (r["version"], int(r["seed"])): r
            for r in csv.DictReader(f)
            if r["arm"] == "16" and r["code"] == "all" and r["seed"] != "all"
        }
    details, tickets, rows, firsts = [], [], [], []
    with ProcessPoolExecutor(14) as p:
        for (_, v, s), (ts, ds, first, orders, raw) in zip(
            jobs, p.map(audit, jobs), strict=True
        ):
            ref = expected[v, s]
            check(
                all(
                    int(ref[k]) == raw[k]
                    for k in ("jump100", "pairs", "sweep100", "own")
                ),
                v,
                s,
                raw,
            )
            if v == "base":
                baseline = orders
            if first:
                o = baseline[first["old"]]
                check(
                    (o["owner"], o["plan"], o["qty"])
                    == (ts[0]["owner"], ts[0]["plan"], ts[0]["old_qty"]),
                    o,
                )
                check(o["filled"] == o["qty"] or o["reason"], o)
                firsts.append(
                    dict(
                        seed=s,
                        **first,
                        base_filled=o["filled"],
                        base_end=o["end"],
                        base_reason="Filled"
                        if o["filled"] == o["qty"]
                        else o["reason"],
                    )
                )
            details.extend(ds)
            tickets.extend(ts)
            count = Counter()
            for r in ds:
                count.update(
                    {
                        k: r[k]
                        for k in (
                            "direct",
                            "touch",
                            "sweep",
                            "turn",
                            "static_cross",
                            "cent",
                        )
                    }
                )
                count.update(
                    [r["move"], r["role"], "same_tick" if r["gap"] == 0 else "later"]
                )
            rows.append(
                dict(
                    seed=s,
                    version=v,
                    orders=len(ts),
                    pairs=raw["pairs"],
                    jumps=len(ds),
                    sweep100=raw["sweep100"],
                    **{
                        k: count[k]
                        for k in "up down direct touch sweep turn static_cross cent same_tick later P T H R".split()
                    },
                )
            )
    check(len(tickets) == 19, "与 R31 原价实撤张数不符", len(tickets))
    out.mkdir()
    for name, data in (
        ("orders", tickets),
        ("first", firsts),
        ("seeds", rows),
        ("details", details),
    ):
        write(out / (name + ".csv"), data)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
