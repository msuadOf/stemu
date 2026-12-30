"""逐张对账连续竞价申报。跟踪首笔实成、部分成交、日终余量与拒单。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass
from itertools import product
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r31/retail"))
from retail import SEEDS, CODES, check, day, stamp, write  # noqa: E402


@dataclass(slots=True)
class Ticket:
    tick: int
    code: int
    account: int
    side: str
    role: str
    qty: int
    got: int = 0
    first: int = 0
    outcome: str = ""
    stop: int = 0

    def fill(self, t, code, side, active, q):
        check(
            code == self.code
            and side == self.side
            and not self.stop
            and self.tick <= t
            and day(t) == day(self.tick)
            and self.got + q <= self.qty,
            self,
            t,
            q,
        )
        if active == side:
            check(t == self.tick, self, t)
        if not self.first:
            self.first = t
            if active is None:
                self.outcome = "close"
            elif t > self.tick:
                self.outcome = "later"
            else:
                self.outcome = "active" if active == side else "same_passive"
        self.got += q
        if self.got == self.qty:
            self.stop = t

    def terminate(self, t, who, code, q, reason, rejection):
        check(
            not self.stop
            and self.account == who
            and self.code == code
            and self.got + q == self.qty
            and self.tick <= t
            and day(t) == day(self.tick),
            self,
            t,
            q,
        )
        # 本实验只统计 Real 的当日连续限价单。新的终止分支需另行核对，勿混入自主撤回。
        if self.role != "other":
            check(
                reason in ("Voluntary", "Aborted")
                or (reason == "DayEnd" and stamp(t) == 255)
                or (
                    self.role == "retail"
                    and isinstance(reason, dict)
                    and "RetailReview" in reason
                ),
                self,
                reason,
                t,
            )
        self.stop = t
        if reason == "Aborted":
            check(
                not self.got and t == self.tick and rejection == "PriceCageExceeded",
                self,
                reason,
                rejection,
            )
            self.outcome = "rejected"
        elif not self.got:
            self.outcome = "expired" if reason == "DayEnd" else "cancelled"


def scan(lines, amounts):
    # 订单按日清算。以 F31 核对每一腿，只有连续竞价的新单进入分母。
    orders = {}
    arrivals = {}
    rejects = {}
    totals = Counter()
    for line in lines:
        if line.startswith("N31,"):
            _, raw_t, oid, phase, _, side, q, _, _ = line.split(",")
            if phase == "Continuous":
                oid = int(oid)
                check(oid not in arrivals, oid)
                arrivals[oid] = (int(raw_t), side, int(q))
        elif line.startswith("J31,"):
            _, oid, reason = line.strip().split(",")
            oid = int(oid)
            if oid in arrivals:
                check(oid not in rejects, oid)
                rejects[oid] = reason
        elif line.startswith("F31,"):
            _, d, p, body = line.split(",", 3)
            p = int(p)
            t = (int(d) - 1) * 255 + p
            ((kind, x),) = json.loads(body).items()
            i = x["code"]
            q = int(x["qty"])
            check(1 <= p <= 255 and q > 0 and 0 <= i < 5, t, i, q)
            if kind == "Execution":
                active = x["side"]
                check(
                    active in ("Buy", "Sell")
                    if 16 <= p <= 252
                    else p in (10, 255) and active is None,
                    t,
                    x,
                )
                totals[t, i] += q
                # 按 ADR-0042，maker 是卖腿，taker 是买腿。主动方由 side 判定。
                for role, side in (("maker", "Sell"), ("taker", "Buy")):
                    oid = x[role]
                    check(oid in orders, t, x)
                    orders[oid].fill(t, i, side, active, q)
                continue
            oid = x["order"]
            who = int(x["account"])
            if kind == "Terminated":
                check(oid in orders, t, x)
                if oid in arrivals:
                    orders[oid].terminate(t, who, i, q, x["reason"], rejects.get(oid))
                else:
                    rec = orders[oid]
                    check(
                        not rec.stop
                        and rec.got + q == rec.qty
                        and rec.account == who
                        and i == rec.code
                        and day(t) == day(rec.tick),
                        rec,
                        t,
                        x,
                    )
                    rec.stop = t
                continue
            check(
                kind == "Submitted"
                and oid not in orders
                and oid >> 32 == i
                and 1 <= who <= 531
                and x["side"] in ("Buy", "Sell"),
                t,
                x,
            )
            role = "other"
            if 16 <= p <= 252:
                check(arrivals.get(oid) == (t, x["side"], q), t, x)
                if who <= 500:
                    check("Retail" in x["motive"], t, x)
                    role = "retail"
                elif who <= 525 and x["plan"] is None:
                    check(x["motive"] == "InstitutionIntraday", t, x)
                    role = "t"
            else:
                check(oid not in arrivals, t, x)
            orders[oid] = Ticket(t, i, who, x["side"], role, q)
    check(totals == Counter(amounts), "分时与逐笔成交数量不符")
    check(arrivals.keys() <= orders.keys(), "缺少申报")
    for oid, r in orders.items():
        check(r.stop, oid, r)
        if oid in arrivals:
            check((oid in rejects) == (r.outcome == "rejected"), oid, r)
            if r.role != "other":
                yield r, amounts[r.tick, r.code] == 0


def by_side(records):
    sides = {"Buy": Counter(), "Sell": Counter()}
    for r, zero in records:
        summary = sides[r.side]
        role = r.role
        summary[role, "orders"] += 1
        summary[role, r.outcome] += 1
        summary[role, "filled"] += int(bool(r.got))
        summary[role, "full"] += int(r.got == r.qty)
        summary[role, "zero_orders"] += int(zero)
        summary[role, "zero_filled"] += int(zero and r.got > 0)
        if r.outcome == "rejected":
            continue
        delay = (r.first or r.stop) - r.tick
        if delay:
            summary[role, "age", delay, bool(r.got)] += 1
    return sides


def group(records):
    sides = by_side(records)
    return sides["Buy"] + sides["Sell"]


def pct(n, d):
    check(0 <= n <= d, n, d)
    return round(100 * n / d, 4) if d else None


def summarize(c):
    row = {}
    for role in ("retail", "t"):
        n = {
            k: c[role, k]
            for k in "orders filled rejected zero_orders zero_filled active same_passive later close full cancelled expired".split()
        }
        count = n["orders"]
        hit = n["filled"]
        accept = count - n["rejected"]
        check(
            hit == sum(n[k] for k in ("active", "same_passive", "later", "close"))
            and accept == hit + n["cancelled"] + n["expired"],
            n,
        )
        n.update(
            pct=pct(hit, count),
            accepted_pct=pct(hit, accept),
            zero_pct=pct(n["zero_filled"], n["zero_orders"]),
        )
        ages = [(k[2], k[3], v) for k, v in c.items() if k[:2] == (role, "age")]
        waits = sorted(d for d, done, v in ages if done for _ in range(v))
        check(len(waits) == n["later"] + n["close"], n)
        n["wait_p50"] = median(waits) if waits else None
        n["wait_p90"] = waits[(9 * len(waits) - 1) // 10] if waits else None
        for t in (1, 5, 15, 30, 60):
            queued = sum(v for d, _, v in ages if d >= t)
            filled = sum(v for d, done, v in ages if d >= t and done)
            n[f"queued{t}"] = queued
            n[f"filled{t}"] = filled
            n[f"pct{t}"] = pct(filled, queued)
        row.update({role + "_" + k: v for k, v in n.items()})
    return row


def process(job):
    root, v, a, s = job
    stem = root / v / f"arm-{a}" / str(s)
    amounts = {}
    with stem.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            d, p, i = int(r["day"]), int(r["tick"]), CODES.index(r["code"])
            k = (d - 1) * 255 + p, i
            check(k not in amounts and 1 <= p <= 255 and 1 <= d <= 25, stem, r)
            amounts[k] = int(r["qty"])
    check(len(amounts) == 255 * 125, stem)
    with stem.with_suffix(".log").open() as f:
        try:
            c = by_side(scan(f, amounts))
        except ValueError as exc:
            raise ValueError(stem, exc) from exc
    return (v, a, s), c


def verify_reference(row, ref):
    # R35 的 retail_orders 只统计无量分钟。另从 R31 各次观察记录的意图数量复核总申报。
    check(
        row["retail_zero_orders"] == int(ref["retail_orders"])
        and row["retail_zero_filled"] == int(ref["later_filled"])
        and row["t_zero_orders"] == int(ref["TB"]) + int(ref["TS"]),
        row,
        ref,
    )
    if "retail_sent" in ref:
        check(row["retail_orders"] == int(ref["retail_sent"]), row, ref)


def references():
    prior = Path(__file__).resolve().parents[2] / "r35"
    refs = {}
    for table in ("zeros/results/seeds.csv", "results/wide.csv"):
        with (prior / table).open() as f:
            for r in csv.DictReader(f):
                key = r["version"], int(r["arm"]), int(r["seed"])
                check(key not in refs, key)
                refs[key] = r
    return refs


def main(root, out, versions):
    check(versions and len(set(versions)) == len(versions), versions)
    out.mkdir()
    jobs = [(root, *x) for x in product(versions, (16, 316), SEEDS)]
    print(len(jobs), "局，14 路核对 F31 双腿、拒单和成交等待", flush=True)
    combined = defaultdict(Counter)
    side_totals = defaultdict(Counter)
    seeds = []
    refs = references()
    prior_versions = {k[0] for k in refs}
    with ProcessPoolExecutor(14) as pool:
        for (v, a, s), sides in pool.map(process, jobs):
            for side, c in sides.items():
                side_totals[v, a, side].update(c)
            c = sides["Buy"] + sides["Sell"]
            combined[v, a].update(c)
            row = dict(version=v, arm=a, seed=s, **summarize(c))
            if v in prior_versions:
                verify_reference(row, refs[v, a, s])
            seeds.append(row)
    write(out, "seeds.csv", seeds)
    write(
        out,
        "sides.csv",
        [
            dict(version=v, arm=a, side=side, **summarize(c))
            for (v, a, side), c in side_totals.items()
        ],
    )
    write(
        out,
        "market.csv",
        [dict(version=v, arm=a, **summarize(c)) for (v, a), c in combined.items()],
    )


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
