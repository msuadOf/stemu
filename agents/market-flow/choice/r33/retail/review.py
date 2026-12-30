"""从 K31 限价、F31 事实重建真实盘口，逐次核对 RR33 旧单复核。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import json
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r32/keep"))
from audit import SEEDS, check, day, read, revisit, stale, stamp, validate, write  # noqa: E402
from retail import CODES, cross  # noqa: E402


class Book:
    def __init__(self):
        self.live = {}
        self.owned = defaultdict(dict)
        self.levels = defaultdict(Counter)

    def add(self, order, owner, code, sign, price, qty, tick):
        check(order not in self.live and qty > 0, order)
        self.live[order] = owner, code, sign, price, tick
        self.owned[owner, code][order] = qty
        self.levels[code, sign][price] += qty

    def remove(self, order, qty):
        owner, code, sign, price, tick = self.live[order]
        orders = self.owned[owner, code]
        levels = self.levels[code, sign]
        check(0 < qty <= orders[order] <= levels[price], order, qty)
        orders[order] -= qty
        levels[price] -= qty
        if not orders[order]:
            del self.live[order], orders[order]
        if not levels[price]:
            del levels[price]

    def snapshot(self, owner, code, tick):
        orders = self.owned[owner, code]
        signs = {self.live[o][2] for o in orders}
        check(len(signs) == 1, owner, code, tick, orders)
        (sign,) = signs
        levels = self.levels[code, sign]
        top = (max if sign > 0 else min)(levels)
        best, first = min((self.live[o][3] * -sign, self.live[o][4]) for o in orders)
        return (
            sign * sum(orders.values()),
            -sign * best,
            top,
            levels[top],
            tick - first,
            len(orders),
        )


def decision(r, verdict, snapshot):
    qty, price, top, depth, age, count = snapshot
    prior = bool(r.want and (r.want * qty < 0 or cross(r, r.limit)))
    if qty * r.delta < 0:
        why = "other"
    elif verdict == "veto":
        why = "revoke"
    elif abs(qty) > abs(r.want or r.delta):
        why = "excess"
    elif verdict == "trim":
        why = "fit"
    elif age and top == price and depth >= abs(qty):
        why = "queue"
    else:
        why = "release"
    return why, prior, prior or why in ("release", "excess", "revoke")


def stable(a, b):
    return all(
        getattr(a, k) == getattr(b, k)
        for k in ("bid", "ask", "trades", "score", "held", "cost")
    )


def replay(stem, episodes, v):
    book = Book()
    prices = {}
    rejected = {}
    details = {}
    actual = {}
    plans = {}
    ended = {}
    executions = defaultdict(list)
    verdicts = {}
    last = 0
    with stem.with_suffix(".log").open() as fp:
        for line in fp:
            if line.startswith("K31,"):
                _, order, price, lo, hi = line.split(",")
                check(int(order) not in prices, line)
                prices[int(order)] = int(price)
            elif line.startswith("RK32,"):
                _, t, o, ver, q, c, s, left = line.strip().split(",")
                key = int(t), int(o)
                check(key not in details, line)
                details[key] = ver, q, int(c), int(s), int(left)
            elif line.startswith("RR33,"):
                _, t, o, code, ver, why, *fields = line.split(",")
                key = int(t), int(o)
                check(key not in actual, line)
                actual[key] = (int(code), ver, why, *map(int, fields))
            elif line.startswith("R31,"):
                _, t, o, _ = line.split(",", 3)
                key = int(t), int(o)
                r = episodes[key].r
                check(last < r.tick, last, r)
                old = book.owned[r.owner, r.code]
                snapshot = book.snapshot(r.owner, r.code, r.tick) if old else None
                qty = snapshot[0] if old else 0
                ver, _, _ = validate(r, details.pop(key, None), v != "base", qty)
                verdicts[key] = ver
                if (
                    not old
                    or ver not in ("veto", "wait", "trim")
                    or not 16 <= stamp(r.tick) <= 252
                ):
                    continue
                why, prior, cancel = decision(r, ver, snapshot)
                qty, price, top, depth, age, count = snapshot
                check(top == (r.bid if qty > 0 else r.ask), r, snapshot)
                if v == "keep_review":
                    got = actual.pop(key)
                    check(
                        got
                        == (
                            r.code,
                            ver,
                            why,
                            qty > 0,
                            abs(qty),
                            price,
                            top,
                            depth,
                            age,
                            count,
                            prior,
                            cancel,
                        ),
                        got,
                        r,
                        snapshot,
                        prior,
                        cancel,
                    )
                check(
                    r.cancel == (cancel if v == "keep_review" else prior)
                    and not r.intents,
                    r,
                    prior,
                    cancel,
                )
                plans[key] = (why, cancel and not prior, snapshot, tuple(old))
            elif line.startswith("F31,"):
                _, d, t, raw = line.split(",", 3)
                now = (int(d) - 1) * 255 + int(t)
                check(now >= last, now, last)
                last = now
                ((kind, data),) = json.loads(raw).items()
                qty = int(data["qty"])
                if kind == "Execution":
                    for leg in ("taker", "maker"):
                        executions[data[leg]].append((now, qty))
                        book.remove(data[leg], qty)
                else:
                    order = data["order"]
                    owner, code = int(data["account"]), data["code"]
                    if kind == "Submitted":
                        # 无 K31 的拒单必须在同拍等量终结，永不进入盘口。
                        if order not in prices:
                            check(order not in rejected, line)
                            rejected[order] = now, owner, code, qty
                            continue
                        book.add(
                            order,
                            owner,
                            code,
                            1 if data["side"] == "Buy" else -1,
                            prices.pop(order),
                            qty,
                            now,
                        )
                    else:
                        if order in rejected:
                            check(
                                kind == "Terminated"
                                and data["reason"] == "Aborted"
                                and rejected.pop(order) == (now, owner, code, qty),
                                line,
                            )
                            continue
                        check(
                            kind == "Terminated"
                            and book.owned[owner, code][order] == qty,
                            line,
                        )
                        ended[order] = now, data["reason"]
                        book.remove(order, qty)
    check(
        not any((book.live, prices, details, actual, rejected))
        and len(verdicts) == len(episodes),
        stem,
        len(book.live),
        len(prices),
        len(details),
        len(actual),
    )
    return plans, ended, verdicts, executions


def run(job):
    root, v, a, s = job
    stem = root / v / f"arm-{a}" / str(s)
    episodes, fills = read(stem)
    check(max(t for t, _ in episodes) > 24 * 255, stem, "不足 25 个交易日")
    plans, ended, verdicts, executions = replay(stem, episodes, v)
    links = revisit([e.r for e in episodes.values()])
    prior = {}
    stats = Counter()
    samples = []
    first = True
    declines = Counter()
    for key, e in episodes.items():
        r = e.r
        if not 16 <= stamp(r.tick) <= 252:
            continue
        stats.update(
            observed=1,
            cancel=r.cancel,
            submitted=r.intents,
            active=len(e.active_orders),
            active_buy=len(e.active_orders) if r.want > 0 else 0,
        )
        if (
            r.style == "DipBuyer"
            and r.motive in ("Pullback", "RangeBreakdown")
            and r.delta > 0
        ):
            stats["dip"] += 1
            stats["dip_keep"] += int(r.orig == r.code and r.want > 0)
        if r.style == "Noise" and r.motive == "BaselinePositioning" and r.delta:
            stats["noise_flip"] += int(r.orig == r.code and r.delta * r.want < 0)
        pair = r.owner, r.code
        if r.want:
            old = prior.get(pair)
            if (
                old
                and day(old.tick) == day(r.tick)
                and (stamp(old.tick) <= 135) == (stamp(r.tick) <= 135)
                and r.tick - old.tick <= 15
                and not any(old.tick <= t < r.tick for t in fills[pair])
            ):
                flip = old.want * r.want < 0
                stats["repeat"] += 1
                stats["flip"] += int(flip)
                if stable(old, r):
                    stats["strict_repeat"] += 1
                    stats["strict_flip"] += int(flip)
                    if flip:
                        stats["strict_submit_both"] += int(
                            bool(old.intents and r.intents)
                        )
                        stats["strict_noise"] += int(r.style == "Noise")
                        stats["strict_baseline_both"] += int(
                            old.motive == r.motive == "BaselinePositioning"
                        )
                        stats["strict_pending"] += int(bool(r.pending))
                        stats["strict_ineligible"] += int(
                            not (old.eligible and r.eligible)
                        )
            prior[pair] = r
        if key not in plans:
            continue
        why, extra, snapshot, orders = plans[key]
        qty, price, top, depth, age, count = snapshot
        ver = verdicts[key]
        again = links[key][1]
        times = [
            t
            for t in fills[pair]
            if r.tick <= t and day(t) == day(r.tick) and (not again or t < again.tick)
        ]
        # 首次扫描没有按股数保存逐笔，本次统一按旧委托 ID 和时间窗核对。
        matched = sum(q for order in orders for t, q in executions[order] if t in times)
        check(bool(times) == bool(matched) and matched <= abs(qty), r, times, orders)
        stats.update(stale(ver, r.delta, r.want, qty, matched, 0))
        stats["review"] += 1
        stats[why] += 1
        stats["extra"] += int(extra)
        stats["multi"] += int(count > 1)
        if r.cancel:
            check(
                all(
                    ended[o][0] == r.tick
                    and ended[o][1]["RetailReview"]["reason"] == r.reason
                    for o in orders
                ),
                r,
                orders,
            )
            stats["verified_cancel_orders"] += count
            check(not matched, r, orders)
        declines.update(orders if extra else ())
        if (
            (first and extra)
            or (matched and extra)
            or (a == 316 and s == 503 and 17179869349 in orders)
        ):
            samples.append(
                dict(
                    version=v,
                    arm=a,
                    seed=s,
                    first=int(first and extra),
                    day=day(r.tick),
                    tick=stamp(r.tick),
                    owner=r.owner,
                    stock=CODES[r.code],
                    verdict=ver,
                    why=why,
                    qty=qty,
                    price=price,
                    top=top,
                    depth=depth,
                    age=age,
                    orders=" ".join(map(str, orders)),
                    cancel=r.cancel,
                    fill=matched,
                    first_fill=stamp(min(times)) if times else "",
                )
            )
            if extra:
                first = False
    stats["unique_extra"] = len(declines)
    print(v, a, s, len(episodes), flush=True)
    return v, a, s, stats, samples


def prefix(path, day_id, tick):
    records = []
    with path.open() as fp:
        for line in fp:
            if line.startswith("F31,"):
                _, d, t, raw = line.split(",", 3)
                if (int(d), int(t)) >= (day_id, tick):
                    break
                records.append(line)
    return records


def compare(root, trace):
    pairs = {}
    for row in trace:
        if row["first"]:
            pairs[row["arm"], row["seed"], row["version"]] = row
    results = []
    for a in (16, 316):
        for s in SEEDS:
            p, q = (pairs[a, s, v] for v in ("keep", "keep_review"))
            check(
                all(
                    p[k] == q[k]
                    for k in p
                    if k not in {"version", "cancel", "fill", "first_fill"}
                )
                and not p["cancel"]
                and q["cancel"],
                p,
                q,
            )
            x, y = (
                prefix(root / v / f"arm-{a}" / f"{s}.log", p["day"], p["tick"])
                for v in ("keep", "keep_review")
            )
            check(x == y, a, s)
            results.append(
                dict(
                    arm=a,
                    seed=s,
                    day=p["day"],
                    tick=p["tick"],
                    stock=p["stock"],
                    owner=p["owner"],
                    orders=p["orders"],
                    matched_prefix=len(x),
                )
            )
    return results


def main(root, out, versions):
    check(bool(versions) and set(versions) <= {"base", "keep", "keep_review"}, versions)
    print("14 路，逐订单核对余量、限价、排队与回执", flush=True)
    out.mkdir()
    jobs = [(root, v, a, s) for v in versions for a in (16, 316) for s in SEEDS]
    seeds = []
    trace = []
    totals = defaultdict(Counter)
    with ProcessPoolExecutor(14) as pool:
        for v, a, s, n, examples in pool.map(run, jobs):
            totals[v, a].update(n)
            seeds.append(dict(version=v, arm=a, seed=s, **n))
            trace.extend(examples)
    write(
        out, "totals.csv", [dict(version=v, arm=a, **n) for (v, a), n in totals.items()]
    )
    write(out, "seeds.csv", seeds)
    write(out, "trace.csv", trace)
    if {"keep", "keep_review"} <= set(versions):
        write(out, "prefix.csv", compare(root, trace))


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
