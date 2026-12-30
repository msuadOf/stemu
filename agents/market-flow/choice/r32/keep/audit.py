"""从复核记录、实际受理和处置逐笔复算原意、在途余量及再观察。"""

import csv
import gzip
import json
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r31/retail"))
from retail import SEEDS, calm_days, check, day, guard, read, signal, stamp, write  # noqa: E402

REVIEWED = {
    "BaselinePositioning",
    "InsufficientHistory",
    "Pullback",
    "Momentum",
    "RangeBreakout",
    "RangeBreakdown",
    "PersonalAnalysis",
}


def reconsider(delta, score):
    if not delta:
        return "idle", 0
    if score is None:
        return "unrated", delta
    if score == 0:
        return "neutral", delta
    if score * delta > 0:
        return "confirm", delta
    if abs(score) >= 2000:
        return "veto", 0
    lots = abs(delta) // 200
    return ("trim", lots * (100 if delta > 0 else -100)) if lots else ("wait", 0)


def validate(r, record, keep, qty):
    check(bool(qty) == bool(r.pending) and (qty < 0) == bool(r.sell), r, qty)
    if not keep:
        check(record is None, r)
        return "base", r.reason, -1
    check(r.orig == r.code and r.reason == r.motive, r)
    if r.motive not in REVIEWED:
        check(record is None and r.delta == r.want and r.initial == r.action, r)
        return "prior", r.reason, -1
    check(record is not None, r)
    verdict, quote, other, strength, sale = record
    score = int(r.score) if r.score else None
    check((verdict, r.want) == reconsider(r.delta, score), r, record)
    check(sale == max(0, -qty), r, record, qty)
    check(
        (other == -1 and strength == 0)
        or (0 <= other < 5 and other != r.code and abs(strength) > abs(score or 0)),
        r,
        record,
    )
    independent = r.motive in ("BaselinePositioning", "InsufficientHistory")
    check(
        quote == (r.reason if independent and not score else "PersonalAnalysis"),
        r,
        record,
    )
    return verdict, quote, other


class Book:
    def __init__(self):
        self.live = {}
        self.positions = Counter()

    def quantity(self, k):
        return self.positions[k]

    def submit(self, key, k, qty, buy):
        sign = 1 if buy else -1
        check(
            key not in self.live and qty > 0 and sign * self.positions[k] >= 0,
            key,
            k,
            qty,
        )
        self.positions[k] += sign * qty
        self.live[key] = (k, qty, sign)

    def fill(self, key, qty):
        k, left, sign = self.live[key]
        check(0 < qty <= left, key, qty, left)
        self.positions[k] -= sign * qty
        if qty == left:
            del self.live[key]
        else:
            self.live[key] = (k, left - qty, sign)

    def end(self, key, qty):
        check(self.live[key][1] == qty, key, qty)
        self.fill(key, qty)


def revisit(rows):
    following = {}
    owner = {}
    same = {}
    for r in reversed(rows):
        k = r.owner, r.code
        following[r.tick, r.owner] = (owner.get(r.owner), same.get(k))
        owner[r.owner] = same[k] = r
    return following


def ledger(stem, episodes):
    # R31 在本拍撮合前，F31 是本拍所有决策完成后的拍内事实。
    carry = {}
    book = Book()
    details = {}
    filled = defaultdict(list)
    last = 0
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("RK32,"):
                _, t, o, v, q, c, s, left = line.strip().split(",")
                k = (int(t), int(o))
                check(k not in details, k)
                details[k] = v, q, int(c), int(s), int(left)
            elif line.startswith("R31,"):
                _, t, o, _ = line.split(",", 3)
                k = (int(t), int(o))
                r = episodes[k].r
                check(last < r.tick and k not in carry, k, last)
                carry[k] = book.quantity((r.owner, r.code))
            elif line.startswith("F31,"):
                _, d, t, raw = line.split(",", 3)
                now = (int(d) - 1) * 255 + int(t)
                check(now >= last, now, last)
                last = now
                ((kind, data),) = json.loads(raw).items()
                code, qty = data["code"], int(data["qty"])
                if kind == "Submitted":
                    if "Retail" in data["motive"]:
                        book.submit(
                            (code, data["order"]),
                            (int(data["account"]), code),
                            qty,
                            data["side"] == "Buy",
                        )
                elif kind == "Execution":
                    for leg in ("taker", "maker"):
                        key = code, data[leg]
                        if key in book.live:
                            who, _, sign = book.live[key]
                            filled[who].append((now, sign * qty))
                            book.fill(key, qty)
                else:
                    check(kind == "Terminated", kind)
                    key = code, data["order"]
                    if key in book.live:
                        book.end(key, qty)
    check(
        not book.live
        and len(carry) == len(episodes)
        and details.keys() <= carry.keys(),
        stem,
    )
    return carry, details, filled


def stale(verdict, delta, want, qty, old_buy, old_sell):
    """仅看同向旧单在两次同股复核之间成交的量，不重复计入新增委托。"""
    c = Counter()
    if not qty or verdict not in ("trim", "veto", "wait"):
        return c
    if qty * delta < 0:
        c["opposite_pending"] = 1
        return c
    fill = old_buy + old_sell
    if verdict == "trim":
        c["trim_large"] = int(abs(qty) > abs(want))
        c["trim_excess"] = int(fill > abs(want))
        c["trim_excess_qty"] = max(0, fill - abs(want))
    else:
        c[verdict + "_pending"] = 1
        c[verdict + "_filled"] = int(fill > 0)
        c[verdict + "_qty"] = fill
    return c


def focus(r, calm):
    yield "all"
    if (
        r.style == "DipBuyer"
        and r.motive in ("Pullback", "RangeBreakdown")
        and r.delta > 0
    ):
        yield "dip"
    if (
        r.style == "Momentum"
        and r.motive in ("Momentum", "RangeBreakout")
        and r.delta > 0
    ):
        yield "chase"
    if r.style == "Noise":
        if r.motive == "BaselinePositioning" and r.delta:
            yield "noise"
        if r.bid and r.ask - r.bid == 1 and (day(r.tick), r.code) in calm:
            yield "calm_noise"


def run(job):
    root, out, v, a, s = job
    stem = root / v / f"arm-{a}" / str(s)
    episodes, fills = read(stem)
    calm = calm_days(stem)
    carry, details, filled = ledger(stem, episodes)
    links = revisit([e.r for e in episodes.values()])
    groups = defaultdict(Counter)
    prior = {}
    keep = v in ("keep", "combo")
    with gzip.open(out / f"{v}-{a}-{s}.csv.gz", "xt", compresslevel=1) as stream:
        w = csv.writer(stream, lineterminator="\n")
        w.writerow(
            "tick owner style orig motive initial delta code action reason want eligible score verdict quote deferred pending cancel orders sent active passive auction rest next_tick next_orig revisit revisit_want old_buy_fill old_sell_fill".split()
        )
        for k, e in episodes.items():
            r = e.r
            qty = carry[k]
            verdict, quote, other = validate(r, details.get(k), keep, qty)
            following, again = links[k]
            active = len(e.active_orders)
            old_buy = old_sell = 0
            if qty:
                # 只计本次观察到下次同股复看之前的旧单实成，无下一次时追到日末。
                check(not r.intents, r)
                for t, q in filled[r.owner, r.code]:
                    if (
                        r.tick <= t
                        and day(r.tick) == day(t)
                        and (again is None or t < again.tick)
                    ):
                        if q > 0:
                            old_buy += q
                        else:
                            old_sell -= q
                check(
                    old_buy <= max(0, qty) and old_sell <= max(0, -qty),
                    r,
                    qty,
                    old_buy,
                    old_sell,
                )
            w.writerow(
                [
                    r.tick,
                    r.owner,
                    r.style,
                    r.orig,
                    r.motive,
                    r.initial,
                    r.delta,
                    r.code,
                    r.action,
                    r.reason,
                    r.want,
                    r.eligible,
                    r.score,
                    verdict,
                    quote,
                    other,
                    qty,
                    r.cancel,
                    " ".join(map(str, e.left)),
                    e.sent,
                    e.active,
                    e.passive,
                    e.auction,
                    e.rest,
                    following.tick if following else "",
                    following.orig if following else "",
                    again.tick if again else "",
                    again.want if again else "",
                    old_buy,
                    old_sell,
                ]
            )
            if not 16 <= stamp(r.tick) <= 252:
                continue
            budget = guard(
                r._replace(reason=quote), "guard" if v in ("guard", "combo") else "base"
            )
            n = Counter(
                observed=1,
                original=int(bool(r.delta)),
                pending=int(bool(qty)),
                cancel=r.cancel,
                sent=r.intents,
                active=active,
                active_buy=active if r.want > 0 else 0,
                small=len(e.active_orders & e.small),
                qty=e.active,
                passive=e.passive,
                reference=int(not r.pending and budget == "reference"),
                reviewed=int(verdict not in ("base", "prior")),
            )
            n.update(signal(r))
            n.update(stale(verdict, r.delta, r.want, qty, old_buy, old_sell))
            if r.delta and r.orig == r.code and r.motive in REVIEWED:
                rev, target = reconsider(r.delta, int(r.score) if r.score else None)
                n["shadow_" + rev] += 1
                n["shadow_same"] += int(target != 0)
            n[verdict] += 1
            if other >= 0:
                n["deferred"] += 1
                if following:
                    n["next_seen"] += 1
                    n["next_selected"] += int(following.orig == other)
            if verdict in ("veto", "wait"):
                n["pending_after_stop"] += int(bool(qty))
                n["filled_after_stop"] += int(bool(old_buy + old_sell))
                if qty * r.delta > 0:
                    n["same_pending_stop"] += 1
                    n["same_fill_stop"] += int(bool(old_buy + old_sell))
            if r.want:
                key = r.owner, r.code
                if key in prior:
                    old = prior[key]
                    if (
                        day(old) == day(r.tick)
                        and (stamp(old) <= 135) == (stamp(r.tick) <= 135)
                        and r.tick - old <= 15
                        and not any(old <= t < r.tick for t in fills[key])
                    ):
                        n["repeat"] += 1
                        n["flip"] += int(episodes[old, r.owner].r.want * r.want < 0)
                prior[key] = r.tick
            for label in focus(r, calm):
                groups[label].update(n)
    print(v, a, s, len(episodes), flush=True)
    return v, a, s, groups


def main(root, out, versions):
    print("14 路重建散户复核、在途、实成和再次观察", flush=True)
    out.mkdir()
    jobs = [(root, out, v, a, s) for v in versions for a in (16, 316) for s in SEEDS]
    by_seed = []
    summary = defaultdict(Counter)
    with ProcessPoolExecutor(14) as pool:
        for v, a, s, groups in pool.map(run, jobs):
            for label, n in groups.items():
                summary[v, a, label].update(n)
                if label in ("all", "calm_noise"):
                    by_seed.append(dict(version=v, arm=a, seed=s, group=label, **n))
    write(
        out,
        "summary.csv",
        [
            dict(version=v, arm=a, group=k, **n)
            for (v, a, k), n in sorted(summary.items())
        ],
    )
    write(out, "seeds.csv", by_seed)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
