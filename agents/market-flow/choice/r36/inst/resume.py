"""逐次还原同日撤停后的目标、复核、重开与成交。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HERE / "r35/inst"))
from carry import (  # noqa: E402
    a,
    check,
    count_stop,
    day,
    evidence,
    market,
    plans,
    prefix,
    progress,
    runlog,
    scan,
    would_defer,
)

VERSIONS = ("remember", "inst_test")


def invalidation(old_day, today, old, score, delta):
    check(old_day <= today and delta > 0 and old < 0, old_day, today, old, score, delta)
    if today > old_day:
        return "overnight"
    if score >= 0:
        return "reversed"
    if old - score >= delta:
        return "worse"
    return None


def decision(cause, seen, drop, filled, held, target, proposed, delta):
    check(
        0 <= proposed <= held
        and target >= 0
        and delta > 0
        and filled >= 0
        and seen in (0, 1),
        held,
        target,
        proposed,
        delta,
        filled,
        seen,
    )
    if cause:
        return cause, proposed, 0, 0
    if not proposed:
        return "reset" if seen else "idle", 0, 1, 0
    if not seen and drop >= delta:
        return "wait", 0, 1, 1
    if not filled or held - proposed >= target:
        return "allow", proposed, 1, seen
    if held <= target:
        return "satisfied", 0, 1, seen
    qty = (held - target) // 100 * 100
    return "clip" if qty else "residual", qty, 1, seen


def trace(stem):
    out = {}
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("S36,"):
                at, i, o, *data = map(int, line.rstrip().split(",")[1:])
                check(a.tracked(o, i), line)
                a.unique(out, (o, i, at), data)
    return out


def base_qty(held, score, step):
    q = held * abs(score) * step // 100_000_000
    return q if q == held else q // 100 * 100


def verify_entry(k, data, points, signals, by_id, last, stops, steps):
    o, i, t = k
    (
        seq,
        when,
        target,
        filled,
        old,
        delta,
        before,
        seen,
        today,
        held,
        proposed,
        pv,
        qty,
        active,
        ready,
        after,
    ) = data
    start, score, bar, h, q = by_id[o, seq]
    end, stock, original, change, _ = stops[o, seq]
    check(
        start < end <= t
        and (when, today, stock, target, old, delta)
        == (day(end), day(t), i, h - q, score, change),
        k,
        data,
    )
    check(
        last[o, seq][2] == filled
        and last[o, seq][4] == "Cancelled"
        and old == original
        and not ready,
        k,
        data,
    )
    now, threshold, current, _, _ = evidence(points, signals, k)
    check((before, pv) == (signals[o, i, end][0][2], signals[k][0][2]), k, data)
    check(current == held and threshold == bar, k, data, points[k])
    if proposed:
        check(
            now <= -threshold
            and proposed == base_qty(held, now, steps[o, i, start][1]),
            k,
            data,
            now,
        )
    cause = invalidation(when, today, old, now, delta)
    why, allowed, live, observed = decision(
        cause, seen, before - pv, filled, held, target, proposed, delta
    )
    check((qty, active, after) == (allowed, live, observed), k, data, why)
    return why, now


def price_pivot(values, weights, before, bar):
    check(a.blend(values, weights) <= -bar, values, weights, bar)
    fixed = values.copy()
    fixed[2] = before
    return a.blend(fixed, weights) > -bar


def expiry(old, now, delta, stop, t, scores):
    # 使用本人连续观察序列，以最早退出原目标的证据作分类。
    for at, score in scores:
        if at < stop:
            continue
        if at > t:
            break
        reason = invalidation(day(stop), day(at), old, score, delta)
        if reason:
            return reason
    check(day(stop) == day(t) and old - now < delta, old, now, stop, t)
    return "live"


def read(job):
    root, v, arm, seed = job
    stem = root / v / f"arm-{arm}" / str(seed)
    starts, stops, notices, steps, points, signals, orders, byplan, components = runlog(
        stem
    )
    last = plans(stem)
    decisions = trace(stem)
    check(bool(decisions) == (v == "inst_test"), v, arm, seed)
    # 原有出口回放同时核对主动卖出、资金账户的持股与待售、T+1 和委托终态。
    with TemporaryDirectory() as tmp:
        (Path(tmp) / "exit_noval").symlink_to(
            (root / v).resolve(), target_is_directory=True
        )
        rows, _, _ = a.audit((Path(tmp), "exit_noval", arm, seed))
    _, daily = scan((root / v, arm, seed))
    by_id = {
        (o, p): (t, s, bar, h, q) for (o, i, t), (p, s, bar, h, _, q) in starts.items()
    }
    check(by_id.keys() == last.keys(), stem)
    scores = defaultdict(list)
    for (o, i, t), (s, _, _, _) in points.items():
        if s not in ("outside", "insufficient"):
            scores[o, i].append((t, int(s)))
    for values in scores.values():
        values.sort()
    counts = defaultdict(Counter)
    prior = {}
    waiting = {}
    detail = []
    first = None
    for k, data in sorted(decisions.items()):
        o, i, t = k
        (
            seq,
            when,
            target,
            filled,
            old,
            delta,
            before,
            seen,
            today,
            held,
            proposed,
            pv,
            qty,
            active,
            ready,
            after,
        ) = data
        c = counts[i]
        why, now = verify_entry(k, data, points, signals, by_id, last, stops, steps)
        if (o, seq) in prior:
            prev, pre, was_live = prior[o, seq]
            check(pre == seen and was_live and prev < t, k, data)
        else:
            check(not seen and stops[o, seq][0] == t, k, data)
        prior[o, seq] = t, after, active
        c["review_" + why] += 1
        if seen:
            c["after_wait_" + why] += 1
        # 以每次新触发的暂缓为单位，只统计紧接的一次 S36，避免一笔意图多次计数。
        if (o, seq) in waiting:
            waited, pivotal = waiting.pop((o, seq))
            check(seen and t > waited, k, data)
            c["next_" + why] += 1
            c["next_open"] += k in starts
            c["next_within2"] += t - waited <= 2
            c["next_pivotal_open"] += pivotal and k in starts
        if why == "wait":
            values, weights, _ = signals[k]
            pivot = price_pivot(values, weights, before, int(points[k][1]))
            c["wait_pivotal"] += pivot
            c["wait_partial"] += filled > 0
            waiting[o, seq] = t, pivot
        if why == "clip":
            c["clip_open"] += k in starts
            c["clip_reduced"] += proposed - qty
        if proposed and proposed != qty:
            if first is None or t < first:
                first = t
            check(why in ("wait", "clip", "residual", "satisfied"), k, why)
            detail.append(
                dict(
                    arm=arm,
                    seed=seed,
                    code=a.CODES[i],
                    owner=o,
                    plan=seq,
                    stop=stops[o, seq][0],
                    tick=t,
                    target=target,
                    filled=filled,
                    old=old,
                    now=now,
                    stop_pv=before,
                    pv=pv,
                    held=held,
                    proposed=proposed,
                    approved=qty,
                    reason=why,
                    opened=int(k in starts),
                )
            )
        if not qty:
            check(k not in starts and k not in notices, k, data)
        else:
            check(k in starts or k in notices, k, data)
            if k in notices:
                check(notices[k][7] == qty, k, data)
            if k in starts:
                check(starts[k][-1] == qty, k, data)
                c["confirm_open"] += seen
    for o, seq in waiting:
        stock = stops[o, seq][1]
        counts[stock]["next_absent"] += 1
    prev = {}
    done = {}
    for k in sorted(starts.keys() | notices.keys()):
        o, i, t = k
        c = counts[i]
        score, bar, h, side, _ = evidence(points, signals, k)
        check((k in notices) == ((o, i) in done), k)
        if k in notices:
            seq, d, target, old, delta, today, held, qty, now, defer, on = notices[k]
            check(
                done[o, i] == (seq, d, target, old)
                and today == day(t)
                and (h, score) == (held, now),
                k,
            )
            check(
                on == 1
                and defer
                == would_defer("remember", d, today, target, h, qty, old, now, delta),
                k,
            )
            check((k in starts) != bool(defer), k, notices[k])
            if defer:
                c["deferred"] += 1
                continue
        p, s, threshold, held, sellable, q = starts[k]
        check(
            (s, threshold, held, "Sell") == (score, bar, h, side) and 0 < sellable <= h,
            k,
            starts[k],
        )
        raw = base_qty(h, s, steps[k][1])
        check(
            q == (decisions[k][12] if k in decisions else raw) and steps[k][0] == p,
            k,
            q,
            raw,
        )
        end, goal, filled, remaining, status, _ = last[o, p]
        check(
            t <= end and q == goal and ((o, p) in stops) == (status == "Cancelled"),
            k,
            status,
        )
        progress(
            status, goal, filled, remaining, sum(r["filled"] for r in byplan[o, p])
        )
        c["starts"] += 1
        c["filled"] += filled
        c[status] += 1
        if (o, i) not in prev:
            c["first"] += 1
        elif prev[o, i] is None:
            c["repeat"] += 1
        else:
            old = prev[o, i]
            row = count_stop(
                c, old, k, (s, bar, h, q, filled), points, signals, components
            )
            cancel, old_score, old_target, executed, delta, _ = old
            reason = expiry(old_score, s, delta, cancel, t, scores[o, i])
            c["expiry_" + reason] += 1
            c["pv_" + reason] += int("pv" in row["pivotal"])
            if executed and row["why"] == "over":
                c["partial_over_" + reason] += 1
                if v == "inst_test":
                    check(reason != "live", k, old, row)
            if reason == "live" and v == "inst_test":
                check(k in decisions, k, old, row)
        if status == "Cancelled":
            at, stock, old_score, delta, child = stops[o, p]
            check((end, i, s) == (at, stock, old_score), k)
            if child:
                r = orders[child]
                check(
                    (r["owner"], r["stock"], r["plan"], r["end"], r["reason"])
                    == (o, i, p, end, "Voluntary"),
                    child,
                    r,
                )
            prev[o, i] = end, s, h - q, filled, delta, child
        else:
            prev[o, i] = None
            if status == "Completed":
                done[o, i] = p, day(end), h - q, s
    if v == "inst_test":
        check(prior.keys() == stops.keys(), arm, seed, len(prior), len(stops))
    records = []
    for i, c in sorted(counts.items()):
        check(
            c["review_wait"]
            == sum(
                c["next_" + why]
                for why in (
                    "absent",
                    "clip",
                    "allow",
                    "residual",
                    "satisfied",
                    "reset",
                    "overnight",
                    "reversed",
                    "worse",
                )
            ),
            c,
        )
        check(c["starts"] == c["first"] + c["repeat"] + c["reopen"], i, c)
        check(
            c["reopen"]
            == c["prior_partial"] + c["prior_zero"]
            == sum(
                c["expiry_" + k] for k in ("overnight", "reversed", "worse", "live")
            ),
            i,
            c,
        )
        row = next(r for r in rows if r["code"] == a.CODES[i])
        check(c["starts"] == row["plans"] and c["filled"] == row["filled"], i, c, row)
        c.update(market(daily, a.CODES[i]))
        records.append(dict(version=v, arm=arm, seed=seed, code=a.CODES[i], **c))
    head = None
    if v == "inst_test":
        proofs = []
        for g in VERSIONS:
            with (root / g / f"arm-{arm}" / f"{seed}.log").open() as f:
                proofs.append(prefix(f, first if first else 6376))
        check(proofs[0] and proofs[0] == proofs[1], arm, seed, first)
        head = dict(arm=arm, seed=seed, first=first, facts=len(proofs[0]))
    return records, detail, head


def main(root, out):
    jobs = [
        (root, v, arm, seed) for v in VERSIONS for arm in (16, 316) for seed in a.SEEDS
    ]
    print("14 路并行复算", len(jobs), "局，复核本人减仓目标及各次撤停证据", flush=True)
    records = []
    samples = []
    prefixes = []
    out.mkdir()
    with ProcessPoolExecutor(14) as pool:
        for rows, events, head in pool.map(read, jobs):
            records.extend(rows)
            if head:
                prefixes.append(head)
            for why in ("clip", "wait", "satisfied", "residual"):
                candidates = [r for r in events if r["reason"] == why]
                if candidates:
                    samples.append(
                        min(candidates, key=lambda r: (r["tick"], r["owner"]))
                    )
    # R35 的 remember 各局各股原值独立核对，避免误把不同假设的链条作对照。
    with (HERE / "r35/inst/results/seeds.csv").open() as f:
        refs = {
            (int(r["arm"]), int(r["seed"]), r["code"]): r
            for r in csv.DictReader(f)
            if r["version"] == "remember"
        }
    for row in records:
        if row["version"] == "remember":
            ref = refs.pop((row["arm"], row["seed"], row["code"]))
            for k in "starts filled Completed Cancelled reopen prior_partial prior_zero pv partial_over zero_minutes two missing_bid jump100 no_trade frozen60".split():
                check(row.get(k, 0) == int(ref[k]), k, row, ref)
    check(
        not refs and len(prefixes) == 14 and len(records) == 56,
        len(refs),
        len(prefixes),
        len(records),
    )
    keys = list(dict.fromkeys(k for r in records for k in r))
    a.write(out / "seeds.csv", [{k: r.get(k, 0) for k in keys} for r in records])
    a.write(out / "prefix.csv", prefixes)
    a.write(out / "examples.csv", samples)
    totals = defaultdict(Counter)
    for r in records:
        totals[r["version"], r["arm"]].update({k: r[k] for k in keys[4:] if k in r})
    a.write(
        out / "summary.csv",
        [
            dict(version=v, arm=arm, **{k: c[k] for k in keys[4:]})
            for (v, arm), c in totals.items()
        ],
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
