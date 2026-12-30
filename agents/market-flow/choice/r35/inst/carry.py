"""核对撤停后重开的实际证据，以及延续已完成减仓目标的独立对照。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HERE / "r34/inst"))
from review import a, check, count_gap, opening, plans, progress, prefix  # noqa: E402

from recount import scan  # noqa: E402
from detail import volume  # noqa: E402

VERSIONS = ("exit_fixed", "remember", "carry")


def unreachable(score, delta):
    check(-10000 <= score <= 10000 and delta > 0, score, delta)
    return score - delta < -10000


def atoms(old, new, values, weights, threshold):
    # 固定综合评分中其余四项，只替换量价中的单个输入或整个带符号量能项。
    check(values[2] == volume(*new), new, values)
    causes = []
    for reason, positions in (
        ("ret", [0]),
        ("relative", [1]),
        ("imbalance", [2]),
        ("signed_volume", [0, 1]),
    ):
        mixed = list(new)
        for j in positions:
            mixed[j] = old[j]
        change = values.copy()
        change[2] = volume(*mixed)
        score = a.blend(change, weights)
        if score is None or score > -threshold:
            causes.append(reason)
    return causes


def reentry(target, held, qty, old, now, delta):
    check(target >= 0 and 0 < qty <= held and delta > 0, target, held, qty, delta)
    if old - now >= delta:
        return "worse"
    return "refilled" if held - qty >= target else "over"


def would_defer(v, d, today, target, held, qty, old, now, delta):
    check(v in VERSIONS and 0 <= d <= today, d, today, v)
    reason = reentry(target, held, qty, old, now, delta)
    return reason == "over" and (v == "carry" or d == today)


def withdrawal(old, now, threshold, delta):
    check(
        old <= -threshold < 0
        and (now >= 0 or (now > -threshold and now - old >= delta)),
        old,
        now,
        threshold,
        delta,
    )
    if now >= threshold:
        return "buy"
    return "nonnegative" if now >= 0 else "weak"


def pivots(prev, current, weights, threshold):
    # 固定复评时的其他分量和有效权重，每次仅把一个分量换成撤停时的取值。
    check(
        a.blend(current, weights) <= -threshold and prev[0] is current[0] is None,
        prev,
        current,
    )
    causes = []
    for j, label in enumerate(("trend", "pv", "technical", "experience"), 1):
        mixed = current.copy()
        mixed[j] = prev[j]
        rebuilt = a.blend(mixed, weights)
        if rebuilt is None or rebuilt > -threshold:
            causes.append(label)
    return causes


def day(t):
    return (t - 1) // 255


def market(rows, code):
    subset = [r for (stock, _), r in rows.items() if stock == code]
    check(len(subset) == 25 and not any(r["own"] for r in subset), code)
    fields = ["two", "frozen60", "jump100", "missing_bid", "no_trade"]
    return dict(
        zero_minutes=sum(r["zero"] for r in subset),
        **{k: sum(r[k] for r in subset) for k in fields},
    )


def runlog(stem):
    # 以本人、股票、累计拍对齐，不依赖线程打印先后。
    starts, stops, notices, steps, points, signals, orders = {}, {}, {}, {}, {}, {}, {}
    components = {}
    byplan = defaultdict(list)
    with stem.with_suffix(".log").open() as fp:
        for line in fp:
            if line.startswith("F31,"):
                a.fact(line, orders, byplan)
                continue
            if not line.startswith(
                ("P29,", "G29,", "D29,", "C33,", "T33,", "E32,", "M34,")
            ):
                continue
            tag, at, stock, who, *r = line.rstrip().split(",")
            t, i, o = map(int, (at, stock, who))
            if not a.tracked(o, i):
                check(tag in ("P29", "G29", "D29"), line)
                continue
            k = o, i, t
            if tag == "P29":
                a.unique(points, k, (r[1], r[3], r[4], r[5]))
            elif tag == "G29":
                a.unique(
                    components,
                    k,
                    (int(r[0]) if r[0] else None, float(r[2]), float(r[3])),
                )
            elif tag == "D29":
                a.unique(
                    signals,
                    k,
                    (
                        [int(x) if x else None for x in r[:5]],
                        list(map(int, r[5:10])),
                        int(r[-1]),
                    ),
                )
            elif tag == "C33":
                p, old, delta, child = map(int, r)
                a.unique(stops, (o, p), (t, i, old, delta, child))
            elif tag == "E32":
                a.unique(starts, k, tuple(map(int, r[1:])))
            elif tag == "T33":
                a.unique(steps, k, tuple(map(int, r)))
            else:
                a.unique(notices, k, tuple(map(int, r)))
    check(starts.keys() == steps.keys(), stem)
    return starts, stops, notices, steps, points, signals, orders, byplan, components


def evidence(points, signals, k):
    values, w, price = signals[k]
    score, threshold, held, side = points[k]
    check(
        int(score) == a.blend(values, w) and sum(w) == 10000 and values[0] is None,
        k,
        signals[k],
        points[k],
    )
    return int(score), int(threshold), int(held), side, price


def count_stop(c, old, k, news, points, signals, components):
    o, i, t = k
    end, original, old_target, prior_fills, change, child = old
    score, threshold, h, q, filled = news
    then = o, i, end
    stop_score, cut, _, side, px = evidence(points, signals, then)
    check(cut == threshold and side == "none", then, side)
    state = withdrawal(original, stop_score, cut, change)
    picks = pivots(signals[then][0], signals[k][0], signals[k][1], threshold)
    before, after = components[then], components[k]
    check(signals[then][0][2] == volume(*before), then, before)
    drivers = atoms(before, after, signals[k][0], signals[k][1], threshold)
    gap, same = count_gap(end, t)
    for reason in drivers:
        c["swap_" + reason] += 1
    c["imbalance_same_price"] += "imbalance" in drivers and px == signals[k][2]
    c["ret_same_price"] += "ret" in drivers and px == signals[k][2]
    c["ret_zero"] += "ret" in drivers and 0 in (before[0], after[0])
    c["reopen"] += 1
    c["prior_" + state] += 1
    c["prior_zero" if not prior_fills else "prior_partial"] += 1
    c["prior_child"] += bool(child)
    c["same_day_cancel"] += same
    c["cancel_2"] += gap <= 2
    c["cancel_15"] += gap <= 15
    c["unchanged_price"] += px == signals[k][2]
    c["return_small"] += stop_score - score < change
    c["no_pivot"] += not picks
    c["multiple"] += len(picks) > 1
    for part in picks:
        c[part] += 1
    c["pv_alone"] += picks == ["pv"]
    c["pv_same_price"] += "pv" in picks and px == signals[k][2]
    c["cancel_filled"] += filled
    why = reentry(old_target, h, q, original, score, change)
    c["cancel_" + why] += 1
    if why == "over" and prior_fills:
        c["partial_over"] += 1
        c["partial_over_filled"] += filled
    return dict(
        cancel=end,
        open=t,
        pre_score=original,
        cancel_score=stop_score,
        reopen_score=score,
        stop_px=px,
        reopen_px=signals[k][2],
        stop_pv=signals[then][0][2],
        reopen_pv=signals[k][0][2],
        pivotal="+".join(picks),
        stop_return=before[0],
        reopen_return=after[0],
        stop_relative=before[1],
        reopen_relative=after[1],
        stop_book=before[2],
        reopen_book=after[2],
        sub="+".join(drivers),
        prior_filled=prior_fills,
        prior_target=old_target,
        held=h,
        proposed=q,
        filled=filled,
        why=why,
    )


def watch(arm, seed, notices):
    # 对已处在信号下界附近的目标，分开记录本次与之后的多次等待，标出第一次实际放行。
    grouped = {}
    for (o, i, t), (
        seq,
        d,
        target,
        old,
        delta,
        today,
        held,
        qty,
        now,
        defer,
        on,
    ) in sorted(notices.items()):
        if d == today or not unreachable(old, delta):
            continue
        k = o, i, seq
        if defer:
            info = grouped.setdefault(
                k,
                dict(
                    arm=arm,
                    seed=seed,
                    code=a.CODES[i],
                    owner=o,
                    plan=seq,
                    score=old,
                    target=target,
                    first=t,
                    wait=0,
                    last=0,
                    release=None,
                    end_held=None,
                    end_qty=None,
                    end_target=None,
                ),
            )
            info["wait"] += 1
            info["last"] = t
        elif k in grouped and not grouped[k]["release"]:
            check(on and held - qty >= target, k, t)
            grouped[k].update(
                release=t, end_held=held, end_qty=qty, end_target=held - qty
            )
    return list(grouped.values())


def read(job):
    cache, v, arm, seed = job
    stem = cache / v / f"arm-{arm}" / str(seed)
    starts, stops, notices, steps, points, signals, orders, byplan, components = runlog(
        stem
    )
    last = plans(stem)
    check(len(last) == len(starts), stem)
    # 同时复验 T+1 可售股、委托占用和实际交割，只统计两股的市场结果。
    with TemporaryDirectory() as tmp:
        (Path(tmp) / "exit_noval").symlink_to(
            (cache / v).resolve(), target_is_directory=True
        )
        rows, _, _ = a.audit((Path(tmp), "exit_noval", arm, seed))
    _, daily = scan((cache / v, arm, seed))
    bystock = defaultdict(Counter)
    examples = []
    floors = set()
    current = None
    first = None
    for k in sorted(starts.keys() | notices.keys()):
        o, i, t = k
        score, threshold, h, side, _ = evidence(points, signals, k)
        if current != (o, i):
            current = o, i
            prev = None
            done = None
            bystock[i]["accounts"] += 1
        c = bystock[i]
        check((k in notices) == bool(done), v, k, done)
        if done:
            seq, d, target, old, delta, today, held, qty, now, defer, on = notices[k]
            check(
                (seq, d, target, old) == done
                and today == day(t)
                and delta == 1000
                and (held, now) == (h, score),
                k,
                done,
                notices[k],
            )
            check(
                on == int(v != "exit_fixed")
                and defer
                == would_defer(v, d, today, target, h, qty, old, score, delta),
                k,
                notices[k],
            )
            check(
                (k in starts) != bool(on and defer)
                and side == ("none" if on and defer else "Sell"),
                k,
                side,
                notices[k],
            )
            if today != d and would_defer(
                "carry", d, today, target, h, qty, old, score, delta
            ):
                record = (t, i, o, seq, d, target, old, today, h, qty, score)
                if first is None or record < first:
                    first = record
                c["overnight_reviews"] += 1
                if unreachable(old, delta):
                    c["floor_reviews"] += 1
                    if (o, seq) not in floors:
                        c["floor_plans"] += 1
                        floors.add((o, seq))
                c["older_than_five"] += int(today - d > 5)
                c["max_age"] = max(c["max_age"], today - d)
            if defer and on:
                c["deferred"] += 1
                continue
            check(starts[k][-1] == qty, k)
        p, s, bar, h0, sellable, q = starts[k]
        check(
            (score, threshold, h, side) == (s, bar, h0, "Sell") and 0 < sellable <= h, k
        )
        check(
            steps[k][0] == p
            and q == h * abs(s) * steps[k][1] // 100_000_000 // 100 * 100,
            k,
        )
        end, goal, filled, remaining, status, _ = last[o, p]
        check(
            t <= end and goal == q and ((o, p) in stops) == (status == "Cancelled"),
            k,
            status,
        )
        progress(
            status, goal, filled, remaining, sum(r["filled"] for r in byplan[o, p])
        )
        c["starts"] += 1
        c["filled"] += filled
        c[status] += 1
        if prev is not None:
            oldstatus, prior = prev
            if oldstatus == "Cancelled":
                row = count_stop(
                    c, prior, k, (s, bar, h, q, filled), points, signals, components
                )
                # 每局保留最快的一次重开与前计划已部分成交的示例。
                examples.append(
                    dict(
                        version=v,
                        arm=arm,
                        seed=seed,
                        code=a.CODES[i],
                        owner=o,
                        plan=p,
                        **row,
                    )
                )
            else:
                check(oldstatus == "Completed", k, prev)
                _, same = count_gap(prior, t)
                following, early = opening(prior, t)
                why = reentry(done[2], h, q, done[3], s, 1000)
                c["repeat"] += 1
                c["same_day_done"] += same
                c["next_day"] += following
                c["first15"] += early
                c["same_over"] += same and why == "over"
                c["later_over"] += not same and why == "over"
                c["early_over"] += early and why == "over"
                c["done_" + why] += 1
        if status == "Completed" and unreachable(s, 1000):
            c["cannot_worsen"] += 1
        if status == "Cancelled":
            end_tick, stock, starting, delta, child = stops[o, p]
            check(
                (end_tick, stock, starting, delta) == (end, i, s, 1000), k, stops[o, p]
            )
            if child:
                r = orders[child]
                check(
                    (r["owner"], r["stock"], r["plan"], r["end"], r["reason"])
                    == (o, i, p, end, "Voluntary"),
                    child,
                    r,
                )
            prev = status, (end, s, h - q, filled, delta, child)
        else:
            prev = status, end
            if status == "Completed":
                done = (p, day(end), h - q, s)
    table = []
    for i, c in sorted(bystock.items()):
        check(c["floor_plans"] <= c["cannot_worsen"] <= c["Completed"], i, c)
        check(c["starts"] == c["accounts"] + c["reopen"] + c["repeat"], v, i, c)
        check(
            c["reopen"]
            == c["prior_zero"] + c["prior_partial"]
            == c["prior_weak"] + c["prior_buy"] + c["prior_nonnegative"],
            v,
            i,
            c,
        )
        if v != "exit_fixed":
            check(c["same_over"] == 0, c)
        if v == "carry":
            check(c["later_over"] == 0, c)
        row = next(r for r in rows if r["code"] == a.CODES[i])
        check(
            c["starts"] == row["plans"] and c["filled"] == row["filled"], v, i, c, row
        )
        c.update(market(daily, a.CODES[i]))
        check(c["no_trade"] == row["zero"], row, c)
        table.append(dict(version=v, arm=arm, seed=seed, code=a.CODES[i], **c))
    waits = watch(arm, seed, notices) if v == "carry" else []
    if v == "carry":
        check(
            len(waits) == len(floors)
            and sum(r["wait"] for r in waits)
            == sum(c["floor_reviews"] for c in bystock.values()),
            v,
            arm,
            seed,
        )
    return table, examples, first, waits


def verify(pair):
    arm, seed, parent, trial, old, new = pair
    check(old == new, arm, seed, old, new)
    records = []
    for root, v in ((parent, "remember"), (trial, "carry")):
        with (root / v / f"arm-{arm}" / f"{seed}.log").open() as stream:
            records.append(prefix(stream, old[0] if old else 6376))
    check(records[0] and records[0] == records[1], arm, seed, old)
    keys = "tick stock owner sequence completed_day target old_score today held qty score".split()
    return dict(
        arm=arm,
        seed=seed,
        facts=len(records[0]),
        **dict(zip(keys, old if old else [None] * len(keys), strict=True)),
    )


def main(root, out):
    prior = root.parent / "astra-r34"
    jobs = [
        (root if v == "carry" else prior, v, arm, seed)
        for v in VERSIONS
        for arm in (16, 316)
        for seed in a.SEEDS
    ]
    print("14 路核对机构撤停、重开与实成", len(jobs), "局", flush=True)
    records = {}
    limits = []
    examples = []
    data = []
    out.mkdir()
    with ProcessPoolExecutor(14) as pool:
        for (_, v, arm, s), (rows, samples, first, waits) in zip(
            jobs, pool.map(read, jobs), strict=True
        ):
            data.extend(rows)
            limits.extend(waits)
            records[v, arm, s] = first
            if samples:
                examples.append(min(samples, key=lambda r: r["open"] - r["cancel"]))
                partial = [
                    r for r in samples if r["prior_filled"] and r["why"] == "over"
                ]
                if partial:
                    examples.append(max(partial, key=lambda r: r["filled"]))
        a.write(out / "floor.csv", limits)
        jobs = [
            (
                arm,
                s,
                prior,
                root,
                records["remember", arm, s],
                records["carry", arm, s],
            )
            for arm in (16, 316)
            for s in a.SEEDS
        ]
        a.write(out / "prefix.csv", list(pool.map(verify, jobs)))
    names = list(dict.fromkeys(k for r in data for k in r))
    a.write(out / "seeds.csv", [{k: r.get(k, 0) for k in names} for r in data])
    a.write(out / "examples.csv", examples)
    summary = defaultdict(Counter)
    with (HERE / "r34/inst/results/seeds.csv").open() as fp:
        original = {
            (r["version"], int(r["arm"]), int(r["seed"]), r["code"]): r
            for r in csv.DictReader(fp)
        }
    for r in data:
        v, arm, s, i = [r[k] for k in names[:4]]
        c = summary[v, arm]
        for name in names[4:]:
            n = r.get(name, 0)
            c[name] = max(c[name], n) if name == "max_age" else c[name] + n
        if v != "carry":
            old = original[v, arm, s, i]
            for k, j in [
                ("starts", "starts"),
                ("filled", "filled"),
                ("reopen", "after_Cancelled"),
                ("repeat", "after_Completed"),
                ("first15", "next_first15"),
                ("same_over", "after_done_wait"),
            ]:
                check(r.get(k, 0) == int(old[j]), r, k, old)
    a.write(
        out / "summary.csv",
        [dict(version=v, arm=arm, **c) for (v, arm), c in summary.items()],
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
