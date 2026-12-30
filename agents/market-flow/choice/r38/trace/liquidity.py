"""从做 T 报价，经送达和回报，复核新单到达前已知的 15 分钟静默。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import replace
from itertools import product
from pathlib import Path
import sys

R37 = Path(__file__).resolve().parents[2] / "r37/trade"
sys.path.insert(0, str(R37))
from balance import check, measure, prior_quiet, read, read_minutes, record, write  # noqa: E402
from t_queue import CODES, priority  # noqa: E402


def bucket(bid, ask):
    check(min(bid, ask) >= 0, bid, ask)
    if not bid or not ask:
        return "missing"
    check(bid < ask, bid, ask)
    spread = (ask - bid) * 20000
    mid = bid + ask
    if spread < mid:
        return "<1"
    if spread <= 3 * mid:
        return "1-3"
    if spread < 10 * mid:
        return ">3-10"
    return "10-<100" if spread < 100 * mid else ">=100"


def classify(x, sample, previous):
    bid, ask = x.before_bid, x.before_ask
    same, other = (bid, ask) if x.buy else (ask, bid)
    change = (x.limit - same) if x.buy else (same - x.limit)
    cross = other > 0 and (x.limit >= other if x.buy else x.limit <= other)
    accepted = x.reason != "Aborted"
    old = priority(previous, x.t)
    # prior15 只看本人最有价格优先权的同向未结做 T 委托，含当拍稍后才撤成的单。
    return Counter(
        orders=1,
        aborted=int(not accepted),
        sample=sample,
        one_tick=int(bool(bid) and ask == bid + 1),
        prior15=int(old is not None and x.t - old.t >= 15),
        cross=int(cross),
        better=int(accepted and not cross and bool(same) and change > 0),
        equal=int(accepted and not cross and bool(same) and change == 0),
        worse=int(accepted and not cross and bool(same) and change < 0),
        empty_side=int(accepted and not cross and not same),
        active=int(x.initial_taker),
        filled=int(bool(x.fills)),
    )


def reconcile(orders, log, silent, books):
    prepared = {}
    for line in log:
        if line.startswith("TO34,"):
            _, t, i, o, branch, px, q, s = line.split(",")
            key = int(t), int(i), int(o), branch in ("dip", "bid")
            check(
                key not in prepared
                and branch in ("dip", "bid", "ask", "rise")
                and int(s) in (0, 1),
                line,
            )
            prepared[key] = branch, int(px), int(q), int(s)
    groups = defaultdict(Counter)
    history = defaultdict(list)
    for x in orders:
        k = x.t, x.i, x.owner, x.buy
        check(k in prepared, k)
        branch, px, q, s = prepared.pop(k)
        check((px, q) == (x.limit, x.qty), x, px, q)
        prev = history[(x.t - 1) // 255, x.i, x.owner, x.buy]
        if prior_quiet(x.t, x.i, silent):
            row = classify(x, s, prev)
            bid, ask = books[x.t - 1, x.i]
            check(0 < bid < ask, x, bid, ask)
            last = classify(replace(x, before_bid=bid, before_ask=ask), s, [])
            row["changed_book"] = int((bid, ask) != (x.before_bid, x.before_ask))
            row["prev_1_3"] = int(bucket(bid, ask) == "1-3")
            for field in ("one_tick", "better", "cross"):
                row["prev_" + field] = last[field]
            groups[bucket(x.before_bid, x.before_ask), branch].update(row)
        prev.append(x)
    return groups, len(prepared)


def process(job):
    root, v, arm, seed = job
    stem = root / v / f"arm-{arm}" / str(seed)
    silent, _ = read_minutes(stem)
    orders, updates = read(stem, {})
    check(not updates, stem)
    n = measure(orders.values(), silent)
    n["orders"] = len(orders)
    n["filled"] = sum(bool(x.fills) for x in orders.values())
    n["aborted"] = sum(x.reason == "Aborted" for x in orders.values())
    kinds = ("active", "passive", "later", "close")
    check(n["filled"] == sum(n[k] for k in kinds), stem)
    # 上拍末盘口是决策前可见的对照。N31 则还受同拍先送达的撤单和委托影响。
    with stem.with_suffix(".minute").open() as f:
        books = {
            ((int(r["day"]) - 1) * 255 + int(r["tick"]), CODES.index(r["code"])): (
                int(r["bid"]),
                int(r["ask"]),
            )
            for r in csv.DictReader(f)
            if r["bid"] and r["ask"]
        }
    with stem.with_suffix(".log").open() as f:
        groups, n["not_sent"] = reconcile(orders.values(), f, silent, books)
    b = sum(groups.values(), Counter())
    check(
        b["orders"] == n["prior"]
        and b["filled"] == sum(n["prior_" + k] for k in kinds),
        stem,
    )
    for field in ("active", "better", "cross"):
        check(b[field] == n["prior_" + field], stem, field)
    return v, arm, seed, n, groups


def fields(n):
    # 只导出实际复核的列，避免把其他 R37 专用字段误报为 0。
    return {
        k: v
        for k, v in record(n).items()
        if not k.startswith("quiet15")
        and "changed" not in k
        and k not in ("sent", "improved_top")
    }


def main(root, out, versions):
    seeds = list(map(int, (root / "log/seeds").read_text().split()))
    check(
        len(set(seeds)) == len(seeds) == 7
        and versions
        and len(set(versions)) == len(versions),
        seeds,
        versions,
    )
    with (R37 / "results/seeds.csv").open() as f:
        baseline = {
            (r["version"], int(r["arm"]), int(r["seed"])): r for r in csv.DictReader(f)
        }
    jobs = list(product([root], versions, (16, 316), seeds))
    totals = defaultdict(Counter)
    buckets = defaultdict(Counter)
    rows = []
    print("做 T 逐单复核", len(jobs), "局，14 路", flush=True)
    with ProcessPoolExecutor(14) as pool:
        for v, a, s, n, groups in pool.map(process, jobs):
            totals[v, a].update(n)
            for k, row in groups.items():
                buckets[v, a, *k].update(row)
            summary = fields(n)
            if (v, a, s) in baseline:
                for k, value in summary.items():
                    check(
                        str(value) == baseline[v, a, s][k],
                        v,
                        a,
                        s,
                        k,
                        value,
                        baseline[v, a, s][k],
                    )
            rows.append(
                dict(version=v, arm=a, seed=s, not_sent=n["not_sent"], **summary)
            )
    out.mkdir()
    write(out / "seeds.csv", rows)
    write(
        out / "summary.csv",
        [
            dict(version=v, arm=a, not_sent=n["not_sent"], **fields(n))
            for (v, a), n in totals.items()
        ],
    )
    write(
        out / "buckets.csv",
        [
            dict(version=v, arm=a, bp=b, branch=r, **n)
            for (v, a, b, r), n in sorted(buckets.items())
        ],
    )


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
