"""对齐基础调仓方向、旧单处置和成交，复用 R31/32 的逐笔交割复核。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import json
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r33.retail.review import stable, prefix  # noqa: E402
from audit import check, day, ledger, read, revisit, stale, stamp, validate, write  # noqa: E402
from retail import CODES, SEEDS  # noqa: E402

BASE = "BaselinePositioning"


def window(a, b, fills):
    return (
        0 < b.tick - a.tick <= 15
        and day(a.tick) == day(b.tick)
        and (stamp(a.tick) <= 135) == (stamp(b.tick) <= 135)
        and not any(a.tick <= t < b.tick for t in fills)
    )


def changed_fact(a, b):
    # 为了互斥计数，按可观察事实分桶。分桶并不表示本项就是翻向原因。
    if a.trades != b.trades:
        return "print"
    if (a.bid, a.ask) != (b.bid, b.ask):
        return "quote"
    if a.score != b.score:
        return "score"
    if (a.held, a.cost) != (b.held, b.cost):
        return "holding"
    return "same"


def motive_pair(old, now):
    if old.motive != now.motive:
        return "switch"
    return "both_baseline" if old.motive == BASE else "same_other"


def via_memory(old, r, event, fills):
    stock, t, raw, buy = event
    check(
        old.tick == t
        and r.owner == old.owner
        and stock == r.code == old.code
        and old.motive == BASE
        and old.want
        and old.score
        and stable(old, r)
        and window(old, r, fills),
        old,
        r,
        event,
    )
    check(
        raw in (0, 1) and (old.want > 0) == buy and (not r.want or (r.want > 0) == buy),
        old,
        r,
        event,
    )
    return raw != buy


def revoke(ver, delta, qty):
    return ver == "veto" and delta * qty > 0


def receipt(qty, records):
    check(
        len(records) == len({o for o, n in records})
        and sum(n for o, n in records) == abs(qty),
        qty,
        records,
    )
    return len(records)


def evidence(stem):
    replay = {}
    memory = {}
    receipts = defaultdict(list)
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith(("M34,", "RR33,")):
                tag, t, o, *fields = line.strip().split(",")
                key = int(t), int(o)
                table = memory if tag == "M34" else replay
                check(key not in table, line)
                table[key] = tuple(map(int, fields)) if tag == "M34" else fields
            elif line.startswith("F31,") and '"RetailReview"' in line:
                _, d, t, raw = line.split(",", 3)
                row = json.loads(raw)["Terminated"]
                receipts[
                    (int(d) - 1) * 255 + int(t), int(row["account"]), row["code"]
                ].append((row["order"], int(row["qty"])))
    return replay, memory, receipts


def run(job):
    root, v, a, s = job
    stem = root / v / f"arm-{a}" / str(s)
    episodes, fills = read(stem)
    check(max(t for t, o in episodes) > 24 * 255, stem)
    carry, details, filled = ledger(stem, episodes)
    links = revisit([e.r for e in episodes.values()])
    reviews, memory, receipts = evidence(stem)
    prior = {}
    last_opinion = {}
    stats = Counter()
    samples = []
    first = True
    for key, e in episodes.items():
        r = e.r
        qty = carry[key]
        ver, _, _ = validate(r, details.get(key), True, qty)
        if not 16 <= stamp(r.tick) <= 252:
            continue
        pair = r.owner, r.code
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
            stats["dip_keep"] += int(r.want > 0)
        if r.style == "Noise" and r.motive == BASE and r.delta:
            stats["noise_flip"] += int(r.delta * r.want < 0)
        mem = memory.pop(key, None)
        source = None
        changed = False
        if mem:
            check(v == "memory", v, key)
            source = last_opinion[pair]
            changed = via_memory(source, r, mem, fills[pair])
            stats["recall"] += 1
            stats["overrule"] += changed
            stats["held_direction"] += int(changed and bool(r.want))
            stats["held_pending"] += int(changed and bool(qty))
            stats["held_cancel"] += int(changed and bool(r.cancel))
            stats["held_maintain"] += int(changed and bool(qty) and not r.cancel)
            stats["noise_overrule"] += int(changed and r.style == "Noise")
            stats["held_no_order"] += int(changed and not qty and not r.intents)
            stats["held_submit"] += int(changed and r.intents > 0)
            stats["held_traded"] += int(
                changed and e.active + e.passive + e.auction > 0
            )
        if r.motive == BASE and r.want:
            last_opinion[pair] = source or r
        elif r.motive != "NoSignal" or mem:
            last_opinion.pop(pair, None)
        if r.want:
            old = prior.get(pair)
            if old and window(old, r, fills[pair]):
                flip = old.want * r.want < 0
                stats["repeat"] += 1
                stats["flip"] += int(flip)
                if flip:
                    stats["change_" + changed_fact(old, r)] += 1
                if stable(old, r):
                    stats["strict_repeat"] += 1
                    stats["both_baseline"] += int(old.motive == r.motive == BASE)
                    stats["strict_unrated"] += int(flip and not r.score)
                    stats["strict_cancel"] += int(flip and r.cancel)
                    stats["strict_pending"] += int(flip and r.pending)
                    stats["strict_ineligible"] += int(
                        flip and not (old.eligible and r.eligible)
                    )
                    stats["strict_flip"] += int(flip)
                    stats["strict_submit_both"] += int(
                        flip and bool(old.intents and r.intents)
                    )
                    stats["strict_switch"] += int(
                        flip and motive_pair(old, r) == "switch"
                    )
                    stats["strict_same_other"] += int(
                        flip and motive_pair(old, r) == "same_other"
                    )
                    stats["strict_baseline_both"] += int(
                        flip and old.motive == r.motive == BASE
                    )
            prior[pair] = r
        matched = 0
        first_fill = 0
        if qty and ver in ("veto", "wait", "trim"):
            check(not r.intents, r)
            _, again = links[key]
            for t, n in filled[pair]:
                if (
                    t >= r.tick
                    and day(t) == day(r.tick)
                    and (not again or t < again.tick)
                ):
                    matched += abs(n)
                    if not first_fill:
                        first_fill = stamp(t)
            check(matched <= abs(qty), r, matched)
            stats.update(stale(ver, r.delta, r.want, qty, matched, 0))
        hit = revoke(ver, r.delta, qty)
        if ver == "veto" and qty:
            check(r.cancel == (v == "veto" and hit), r, v, qty)
            if hit:
                stats["buy_pending" if qty > 0 else "sell_pending"] += 1
                if matched:
                    stats["buy_filled" if qty > 0 else "sell_filled"] += 1
                    stats["buy_qty" if qty > 0 else "sell_qty"] += matched
            if v == "veto":
                stock, verdict, why, *props = reviews.pop(key)
                buy, size, price, top, depth, age, count, previous, cancel = map(
                    int, props
                )
                check(
                    int(stock) == r.code
                    and verdict == ver
                    and why == ("revoke" if hit else "other")
                    and buy == (qty > 0)
                    and size == abs(qty)
                    and not previous
                    and cancel == hit
                    and age > 0
                    and top == (r.bid if qty > 0 else r.ask),
                    r,
                    props,
                )
                stats["review"] += 1
                if hit:
                    check(
                        not matched
                        and receipt(qty, receipts[r.tick, r.owner, r.code]) == count,
                        r,
                    )
                    stats["revoke"] += 1
        event = changed if v == "memory" else hit
        if (
            (event and first)
            or (changed and r.intents and stats["held_submit"] <= 2)
            or (hit and matched)
            or (a, s, r.owner, day(r.tick), stamp(r.tick))
            in (
                (316, 503, 2, 1, 86),
                (316, 13, 445, 1, 103),
                (316, 13, 245, 2, 127),
                (316, 13, 245, 2, 128),
                (316, 13, 245, 2, 143),
            )
        ):
            samples.append(
                dict(
                    version=v,
                    arm=a,
                    seed=s,
                    first=int(first and event),
                    day=day(r.tick),
                    tick=stamp(r.tick),
                    stock=CODES[r.code],
                    owner=r.owner,
                    style=r.style,
                    earlier=stamp(mem[1]) if mem else "",
                    raw_buy=mem[2] if mem else "",
                    motive=r.motive,
                    bid=r.bid,
                    ask=r.ask,
                    held=r.held,
                    cost=r.cost,
                    trades=r.trades,
                    score=r.score,
                    initial=r.delta,
                    want=r.want,
                    prior_qty=qty,
                    cancel=r.cancel,
                    submit=r.intents,
                    limit=r.limit,
                    sent=e.sent,
                    traded=e.active + e.passive + e.auction,
                    old_filled=matched,
                    first_fill=first_fill,
                )
            )
            if event:
                first = False
    check(not reviews and not memory, stem, len(reviews), len(memory))
    check(
        sum(n for key, n in stats.items() if key.startswith("change_")) == stats["flip"]
        and stats["change_same"] == stats["strict_flip"]
        and stats["strict_flip"]
        == stats["strict_baseline_both"]
        + stats["strict_switch"]
        + stats["strict_same_other"],
        stem,
    )
    check(
        stats["overrule"]
        == stats["held_no_order"] + stats["held_submit"] + stats["held_pending"],
        stem,
    )
    check(stats["held_maintain"] + stats["held_cancel"] == stats["held_pending"], stem)
    print(v, a, s, stats["veto_filled"], stats["recall"], stats["overrule"], flush=True)
    return v, a, s, stats, samples


def before(job):
    root, row = job
    a, s, v, d, t = (row[k] for k in ("arm", "seed", "version", "day", "tick"))
    x, y = (prefix(root / name / f"arm-{a}" / f"{s}.log", d, t) for name in ("keep", v))
    check(x == y, row)
    return dict(**row, matched_prefix=len(x))


def main(root, out):
    jobs = [
        (root, v, a, s)
        for v in ("keep", "veto", "memory")
        for a in (16, 316)
        for s in SEEDS
    ]
    totals = defaultdict(Counter)
    rows = []
    samples = []
    print("14 路逐笔复验散户两项单变量及对照", flush=True)
    with ProcessPoolExecutor(14) as pool:
        for v, a, s, n, cases in pool.map(run, jobs):
            totals[v, a].update(n)
            rows.append(dict(version=v, arm=a, seed=s, **n))
            samples.extend(cases)
        first = list(
            pool.map(
                before,
                [(root, r) for r in samples if r["first"] and r["version"] != "keep"],
            )
        )
    out.mkdir()
    write(
        out, "totals.csv", [dict(version=v, arm=a, **n) for (v, a), n in totals.items()]
    )
    write(out, "seeds.csv", rows)
    write(out, "trace.csv", samples)
    write(out, "prefix.csv", first)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
