"""按连续竞价主动实成，复核 DipBuyer 首次同股决策和后续卖单。"""

import argparse
import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path

CHOICE = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(CHOICE / "r31/retail"))
from retail import SEEDS, check, day, parse, stamp  # noqa: E402

FIELDS = "bought reviewed added reversed other eligible sent submitted filled lunch lunch_reversed locked".split()


def scan(lines):
    buys = {}
    waiting = {}
    offered = set()
    sells = {}
    accepted = set()
    traded = set()
    c = Counter()
    for line in lines:
        if line.startswith("R31,") and ",DipBuyer," in line:
            r = parse(line)
            key = r.owner, r.code
            if key not in waiting or not 16 <= stamp(r.tick) <= 252:
                continue
            old = waiting.pop(key)
            check(old < r.tick, old, r)
            if day(old) != day(r.tick) or r.tick - old > 15:
                continue
            lunch = stamp(old) < 136 <= stamp(r.tick)
            c["reviewed"] += 1
            c["lunch"] += int(lunch)
            if r.reason != "PositionRisk" or not r.want:
                c["other"] += 1
                c["locked"] += int(r.reason == "T1Locked" and r.want < 0)
            elif r.want > 0:
                c["added"] += 1
            else:
                c["reversed"] += 1
                c["lunch_reversed"] += int(lunch)
                c["eligible"] += int(r.eligible < 0)
                if r.intents:
                    offered.add((r.tick, *key))
            continue
        if not line.startswith("F31,") or not (
            '"Execution"' in line or ('"Submitted"' in line and '"DipBuyer"' in line)
        ):
            continue
        _, d, t, payload = line.split(",", 3)
        tick = (int(d) - 1) * 255 + int(t)
        ((kind, e),) = json.loads(payload).items()
        i = e["code"]
        check(int(e["qty"]) > 0 and 0 <= i < 5, e)
        if kind == "Submitted":
            owner = int(e["account"])
            oid = e["order"]
            motive = e["motive"]["Retail"]
            check(motive["style"] == "DipBuyer" and e["side"] in ("Buy", "Sell"), e)
            if e["side"] == "Buy":
                if motive["reason"] == "PositionRisk":
                    buys[oid] = tick, owner, i
            elif (tick, owner, i) in offered:
                sells[oid] = tick, owner, i
                accepted.add(sells[oid])
        else:
            # ADR-0042 的 taker 是买腿。是否主动另读 side，集合竞价没有主动腿。
            check(kind == "Execution" and e["side"] in ("Buy", "Sell", None), e)
            if e["side"] == "Buy" and e["taker"] in buys:
                born, owner, code = buys[e["taker"]]
                check(
                    tick == born and code == i and 16 <= stamp(tick) <= 252,
                    e,
                    born,
                    tick,
                )
                key = owner, i
                if waiting.get(key) != tick:
                    waiting[key] = tick
                    c["bought"] += 1
            if e["maker"] in sells:
                key = sells[e["maker"]]
                check(
                    key[2] == i and key[0] <= tick and day(key[0]) == day(tick), key, e
                )
                traded.add(key)
    c.update(sent=len(offered), submitted=len(accepted), filled=len(traded))
    check(c["bought"] >= c["reviewed"] == c["added"] + c["other"] + c["reversed"], c)
    check(
        c["reversed"] >= c["eligible"] >= c["sent"] >= c["submitted"] >= c["filled"], c
    )
    return c


def summarize(c):
    return dict(
        **{k: c[k] for k in FIELDS},
        reverse_pct=round(100 * c["reversed"] / c["reviewed"], 4)
        if c["reviewed"]
        else None,
    )


def process(job):
    root, v, arm, seed = job
    path = root / v / f"arm-{arm}" / f"{seed}.log"
    with path.open() as f:
        c = scan(f)
    check(c["bought"] > 0, path, c)
    return (v, arm, seed), c


def main(root, out, versions, legacy=False):
    check(versions and len(set(versions)) == len(versions), versions)
    seeds = (
        SEEDS if legacy else tuple(map(int, (root / "log/seeds").read_text().split()))
    )
    check(
        len(seeds) == len(set(seeds)) == 7 and (legacy or set(seeds).isdisjoint(SEEDS)),
        seeds,
    )
    ref = {}
    if legacy:
        with (CHOICE / "r36/wait/results/review/seeds.csv").open() as f:
            for row in csv.DictReader(f):
                ref[row["version"], int(row["arm"]), int(row["seed"])] = row
    jobs = [(root, *k) for k in product(versions, (16, 316), seeds)]
    print(len(jobs), "局，14 路逐户核对低吸与反手", flush=True)
    by_seed = []
    grouped = defaultdict(Counter)
    with ProcessPoolExecutor(14) as pool:
        for k, c in pool.map(process, jobs):
            v, a, s = k
            if legacy:
                for field, previous in zip(
                    ("bought", "added", "reversed", "other", "sent"),
                    ("dip_buy", "dip_add", "dip_reduce", "dip_other", "dip_sell_sent"),
                    strict=True,
                ):
                    check(c[field] == int(ref[k][previous]), k, field, c, ref[k])
            by_seed.append(dict(version=v, arm=a, seed=s, **summarize(c)))
            grouped[v, a].update(c)
    market = [dict(version=v, arm=a, **summarize(c)) for (v, a), c in grouped.items()]
    out.mkdir()
    for name, rows in (("seeds", by_seed), ("market", market)):
        with (out / f"{name}.csv").open("x") as f:
            writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("root", type=Path)
    cli.add_argument("out", type=Path)
    cli.add_argument("versions", nargs="+")
    cli.add_argument(
        "--legacy", action="store_true", help="读取 R36 原始局，逐种子核对历史归档"
    )
    main(**vars(cli.parse_args()))
