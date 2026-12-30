"""从回报复原本人做 T 在途订单，区分排队、让价、到达后实成及剩余库存。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import dataclass, field
from itertools import product
import json
from pathlib import Path
import sys

CODES = ("000812", "002156", "300260", "600101", "600610")
SEEDS = (7, 13, 89, 503, 2001, 2004, 2018)


def check(ok, *detail):
    if not ok:
        raise ValueError(detail)


def price(buy, original, fair, age, risk, aligned):
    check(
        age > 0 and risk > 0 and (fair > original if buy else fair < original),
        age,
        risk,
        buy,
        fair,
        original,
    )
    time = age * (200 if aligned else 100)
    discount = abs(original - fair) * time // (time + risk)
    return original + discount if buy else original - discount


def update_price(buy, original, fair, age, risk, aligned, extra):
    before = price(buy, original, fair, age, risk, aligned)
    check(before != original and len(extra) in (0, 3), original, before, extra)
    if not extra:
        return before
    prior, visible, own = extra
    check(visible > own >= 0 and prior > 0, extra)
    start = max(prior, original) if buy else min(prior, original)
    shifted = price(buy, start, fair, age, risk, aligned)
    check(shifted != start, extra, shifted)
    return shifted


def stamp(t):
    return (t - 1) % 255 + 1


def streak(t, run, qty, bid, ask):
    check(
        16 <= stamp(t) <= 252 and qty >= 0 and (not bid or not ask or ask > bid),
        t,
        run,
        qty,
        bid,
        ask,
    )
    if qty or not bid or not ask:
        return 0
    return 1 if stamp(t) in (16, 136) else run + 1


@dataclass
class Order:
    oid: int
    t: int
    owner: int
    i: int
    buy: bool
    limit: int
    qty: int
    fills: list = field(default_factory=list)
    terminal: int = 0
    before_bid: int = 0
    before_ask: int = 0
    reason: str = ""
    initial_taker: bool = False

    @property
    def first(self):
        return self.fills[0][0] if self.fills else None

    def left(self, t):
        if t <= self.t or self.terminal and t > self.terminal:
            return 0
        return self.qty - sum(q for u, q in self.fills if u < t)

    def fill(self, t, qty):
        check(
            not self.terminal
            and (self.fills[-1][0] if self.fills else self.t) <= t
            and 0 < qty <= self.left(t + 1),
            t,
            qty,
            self,
        )
        self.fills.append((t, qty))
        if self.left(t + 1) == 0:
            self.terminal = t
            self.reason = "Full"

    def close(self, t, qty):
        check(
            not self.terminal and t >= self.t and qty > 0 and self.left(t + 1) == qty,
            t,
            qty,
            self,
        )
        self.terminal = t


def priority(orders, t):
    # 受理与撤成回执均在当拍决策后。相同价格按更早受理的订单优先。
    return max(
        (o for o in orders if o.left(t) > 0),
        key=lambda o: (o.limit if o.buy else -o.limit, -o.t, -o.oid),
        default=None,
    )


def zero_days(rows):
    counts = Counter()
    quantities = Counter()
    for r in rows:
        k = int(r["day"]), CODES.index(r["code"])
        counts[k] += 1
        check(counts[k] == int(r["tick"]) and int(r["qty"]) >= 0, k, r)
        quantities[k] += int(r["qty"])
    check(all(x == 255 for x in counts.values()), counts)
    return {k for k in counts if not quantities[k]}


def read_minutes(stem):
    runs = Counter()
    silent = {}
    with stem.with_suffix(".minute").open() as f:
        rows = list(csv.DictReader(f))
    for r in rows:
        u = int(r["tick"])
        if not 16 <= u <= 252:
            continue
        i = CODES.index(r["code"])
        t = (int(r["day"]) - 1) * 255 + u
        runs[i] = streak(
            t, runs[i], int(r["qty"]), int(r["bid"] or 0), int(r["ask"] or 0)
        )
        check((t, i) not in silent, t, i)
        silent[t, i] = (runs[i], int(r["qty"]) == 0)
    check(len(silent) == 237 * 25 * 5, stem)
    return silent, zero_days(rows)


def execution(orders, t, r):
    # ADR-0042 的 maker、taker 分别为卖腿和买腿，主动方向只取 side。
    for key, buy in (("maker", False), ("taker", True)):
        oid = r[key]
        if oid in orders:
            x = orders[oid]
            p = int(r["price_cents"])
            check(
                x.i == r["code"]
                and x.buy == buy
                and 0 < p
                and (p <= x.limit if x.buy else p >= x.limit),
                r,
                x,
            )
            if not x.fills and r["side"] == ("Buy" if buy else "Sell"):
                check(t == x.t, r, x)
                x.initial_taker = True
            x.fill(t, int(r["qty"]))


def read(stem, empty):
    orders = {}
    arrival = {}
    candidate = {}
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith(("T36,", "TQ36,")):
                (
                    _,
                    t,
                    i,
                    o,
                    side,
                    accepted,
                    left,
                    old,
                    new,
                    bid,
                    ask,
                    fair,
                    risk,
                    goal,
                    *more,
                ) = line.strip().split(",")
                t, i, o, accepted, left, old, new, bid, ask, fair, risk, goal = map(
                    int, (t, i, o, accepted, left, old, new, bid, ask, fair, risk, goal)
                )
                check(
                    side in ("Buy", "Sell") and 0 < bid < ask and goal in (0, 1), line
                )
                buy = side == "Buy"
                k = t, i, o, buy
                check(k not in candidate and 0 < left and old != new, line)
                check(
                    (old <= bid and fair < ask) if buy else (old >= ask and fair > bid),
                    line,
                )
                extra = tuple(map(int, more))
                check(len(extra) == (3 if line.startswith("TQ36,") else 0), line)
                check(
                    update_price(buy, old, fair, t - accepted, risk, goal, extra)
                    == new,
                    line,
                )
                candidate[k] = (
                    accepted,
                    left,
                    old,
                    new,
                    bid,
                    ask,
                    fair,
                    risk,
                    goal,
                    *extra,
                )
            elif empty and line.startswith("O,"):
                rec = line.split(",")
                key = int(rec[1]), int(rec[3])
                if key in empty and 16 <= int(rec[2]) <= 252:
                    check(
                        rec[4] == "N"
                        and rec[5] in ("R", "P", "T", "H")
                        and rec[6] in ("B", "S"),
                        line,
                    )
                    empty[key][rec[5] + rec[6]] += 1
            elif line.startswith("N31,") and ",Continuous," in line:
                _, t, oid, _, value, side, q, bid, ask = line.split(",")
                oid = int(oid)
                check(
                    oid not in arrival
                    and value.startswith("Fixed(")
                    and value.endswith(")"),
                    line,
                )
                arrival[oid] = (
                    int(t),
                    int(value[6:-1]),
                    side,
                    int(q),
                    int(bid),
                    int(ask),
                )
            elif line.startswith("F31,"):
                if '"Submitted"' in line and '"InstitutionIntraday"' not in line:
                    continue
                _, d, u, body = line.split(",", 3)
                t = (int(d) - 1) * 255 + int(u)
                ((kind, r),) = json.loads(body).items()
                if kind == "Submitted":
                    oid = r["order"]
                    o = int(r["account"])
                    a, px, side, q, bid, ask = arrival[oid]
                    check(
                        501 <= o <= 525
                        and oid not in orders
                        and r["plan"] is None
                        and r["code"] == oid >> 32,
                        line,
                    )
                    check(
                        (t, r["side"], int(r["qty"])) == (a, side, q)
                        and side in ("Buy", "Sell"),
                        line,
                    )
                    orders[oid] = Order(
                        oid,
                        t,
                        o,
                        r["code"],
                        side == "Buy",
                        px,
                        q,
                        before_bid=bid,
                        before_ask=ask,
                    )
                elif kind == "Execution":
                    execution(orders, t, r)
                elif kind == "Terminated":
                    if r["order"] in orders:
                        x = orders[r["order"]]
                        check((x.i, x.owner) == (r["code"], int(r["account"])), line)
                        x.close(t, int(r["qty"]))
                        x.reason = r["reason"]
                else:
                    raise ValueError(line)
    check(
        orders
        and all(
            x.terminal and x.reason and (x.terminal - 1) // 255 == (x.t - 1) // 255
            for x in orders.values()
        ),
        stem,
    )
    return orders, candidate


COLS = (
    "orders filled full aborted expired voluntary first15 residual residual15 residual60 partially_filled "
    "better same worse quiet15 quiet15_buy quiet15_sell quiet15_residual quiet15_repeat quiet15_filled "
    "candidates sent improved_top changed_buy changed_sell changed_filled changed_carry changed_matched "
    "changed_immediate changed_aligned changed_expired changed_quiet15 "
    "changed_better changed_same changed_worse blocked changed_arrival_cross zero_orders zero_filled changed_no_trade changed_taker"
).split()


def check_quote(key, update, old):
    t, i, o, buy = key
    accepted, left, _, _, _, _, _, _, _, *extra = update
    check(
        old is not None
        and (not extra or extra[0] == old.limit)
        and old.t == accepted
        and old.left(t) == left
        and (o, i, buy) == (old.owner, old.i, old.buy),
        key,
        update,
        old,
    )


def summarize(orders, updates, silent, example):
    live = defaultdict(list)
    k = Counter()
    watch = Counter()
    first = None
    sent = set()
    for x in sorted(orders.values(), key=lambda x: (x.t, x.oid)):
        key = x.t, x.i, x.owner, x.buy
        bucket = (x.t - 1) // 255, x.i, x.owner, x.buy
        (run, zero) = silent[x.t, x.i]
        same = live[bucket]
        old = priority(same, x.t)
        same.append(x)
        if old:
            age = x.t - old.t
            better = x.limit > old.limit if x.buy else x.limit < old.limit
            delta = "better" if better else "same" if x.limit == old.limit else "worse"
        episode = example and x.i == 3 and (x.t - 1) // 255 == 13
        changed = updates.get(key)
        for n in [k, watch] if episode else [k]:
            n["orders"] += 1
            n["filled"] += int(bool(x.fills))
            n["zero_orders"] += int(zero)
            n["zero_filled"] += int(zero and bool(x.fills))
            n["first15"] += int(x.first is not None and x.first - x.t >= 15)
            n["full"] += int(x.reason == "Full")
            n["aborted"] += int(x.reason == "Aborted")
            n["expired"] += int(not x.fills and x.reason == "DayEnd")
            n["voluntary"] += int(not x.fills and x.reason == "Voluntary")
            if old:
                n["residual"] += 1
                n["residual15"] += int(age >= 15)
                n["residual60"] += int(age >= 60)
                n["partially_filled"] += int(old.left(x.t) < old.qty)
                n[delta] += 1
            if run >= 15:
                n["quiet15"] += 1
                n["quiet15_buy" if x.buy else "quiet15_sell"] += 1
                n["quiet15_residual"] += int(bool(old))
                n["quiet15_repeat"] += int(bool(old and not better))
                n["quiet15_filled"] += int(bool(x.fills))
            if changed:
                check_quote(key, changed, old)
                accepted, left, original, new, bid, ask, fair, risk, aligned, *extra = (
                    changed
                )
                check(x.limit == new, key, x, changed)
                n["sent"] += 1
                n["improved_top"] += int(new > bid if x.buy else new < ask)
                n["changed_buy" if x.buy else "changed_sell"] += 1
                n["changed_filled"] += int(bool(x.fills))
                n["changed_carry"] += int(old.left(x.t) < old.qty)
                n["changed_matched"] += int(bool(x.fills) and x.first > x.t)
                n["changed_immediate"] += int(x.first == x.t)
                n["changed_no_trade"] += int(zero)
                touch = (
                    bool(x.before_ask and x.before_ask <= new)
                    if x.buy
                    else bool(x.before_bid and x.before_bid >= new)
                )
                n["changed_arrival_cross"] += int(touch)
                n["changed_taker"] += int(x.initial_taker)
                check(not x.initial_taker or touch, x)
                if extra:
                    check(better, x, old, changed)
                n["changed_aligned"] += aligned
                n["changed_expired"] += int(not x.fills and x.reason == "DayEnd")
                n["changed_quiet15"] += int(run >= 15)
                n["changed_" + delta] += 1
        if changed:
            check(key not in sent, key)
            sent.add(key)
            if first is None:
                first = dict(
                    day=(x.t - 1) // 255 + 1,
                    tick=stamp(x.t),
                    code=CODES[x.i],
                    owner=x.owner,
                    side="Buy" if x.buy else "Sell",
                    prior_id=old.oid,
                    prior_price=old.limit,
                    prior_qty=old.qty,
                    prior_left=left,
                    accepted=stamp(accepted),
                    old=original,
                    new=new,
                    bid=bid,
                    ask=ask,
                    fair=fair,
                    risk=risk,
                    aligned=aligned,
                    visible=extra[1] if extra else "",
                    own=extra[2] if extra else "",
                    order=x.oid,
                    qty=x.qty,
                    filled=sum(q for _, q in x.fills),
                    first_fill=stamp(x.first) if x.first else "",
                    end=stamp(x.terminal),
                    reason=x.reason,
                )
    for key, update in updates.items():
        t, i, o, buy = key
        check_quote(key, update, priority(live[(t - 1) // 255, i, o, buy], t))
        for n in [k, watch] if example and i == 3 and (t - 1) // 255 == 13 else [k]:
            n["candidates"] += 1
            n["blocked"] += int(key not in sent)
    for n in (k, watch):
        check(
            n["sent"] + n["blocked"] == n["candidates"]
            and n["orders"]
            == n["filled"] + n["expired"] + n["voluntary"] + n["aborted"],
            n,
        )
        check(
            n["changed_filled"] == n["changed_matched"] + n["changed_immediate"]
            and n["residual"] == n["better"] + n["same"] + n["worse"],
            n,
        )
    return k, watch, first


def process(job):
    root, v, a, s = job
    stem = root / v / f"arm-{a}" / str(s)
    silent, days = read_minutes(stem)
    empty = {key: Counter() for key in sorted(days)}
    orders, updates = read(stem, empty)
    for x in orders.values():
        key = (x.t - 1) // 255 + 1, x.i
        if key in empty:
            check(not x.fills, x)
            empty[key]["t_orders"] += 1
    for (t, i, o, buy), entry in updates.items():
        key = (t - 1) // 255 + 1, i
        if key in empty:
            empty[key]["candidate"] += 1
            empty[key]["improve"] += int(
                entry[3] > entry[4] if buy else entry[3] < entry[5]
            )
    for k, n in empty.items():
        check(n["TB"] + n["TS"] == n["t_orders"], v, a, s, k, n)
    if v in ("wide10", "cage_wide10"):
        check(not updates, v, a, s)
    if v in ("t_adapt", "t_open", "t_queue"):
        check(
            updates
            and all(len(r) == (12 if v == "t_queue" else 9) for r in updates.values()),
            v,
            a,
            s,
        )
    return v, a, s, empty, *summarize(orders, updates, silent, a == 316 and s == 2004)


def write(path, rows):
    check(rows, path)
    with path.open("x") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


def branch(counts):
    return {k: counts[k] for k in COLS}


def main(root, out, versions):
    out.mkdir()
    summary = defaultdict(Counter)
    rows = []
    zeros = []
    cases = []
    firsts = []
    jobs = [(root, *spec) for spec in product(versions, (16, 316), SEEDS)]
    print(f"机构做 T 复查 {len(jobs)} 局，14 路", flush=True)
    with ProcessPoolExecutor(14) as p:
        for v, a, s, empty, n, watch, first in p.map(process, jobs):
            summary[v, a].update(n)
            meta = dict(version=v, arm=a, seed=s)
            rows.append(dict(**meta, **branch(n)))
            for (d, i), c in empty.items():
                zeros.append(
                    dict(
                        **meta,
                        day=d,
                        code=CODES[i],
                        **{
                            k: c[k]
                            for k in (
                                "TB",
                                "TS",
                                "PB",
                                "PS",
                                "HB",
                                "HS",
                                "RB",
                                "RS",
                                "candidate",
                                "improve",
                            )
                        },
                    )
                )
            if a == 316 and s == 2004:
                cases.append(dict(**meta, **branch(watch)))
            if first:
                firsts.append(dict(**meta, **first))
    write(out / "seeds.csv", rows)
    write(out / "case.csv", cases)
    write(
        out / "summary.csv",
        [dict(version=v, arm=a, **branch(n)) for (v, a), n in summary.items()],
    )
    if zeros:
        write(out / "zero.csv", zeros)
    if firsts:
        write(out / "first.csv", firsts)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
