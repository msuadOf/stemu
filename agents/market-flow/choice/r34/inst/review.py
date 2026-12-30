"""核对机构的逐笔减仓、完成后再开与当日记忆。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r32/exit"))
import exit_audit as a  # noqa: E402
from exit_audit import check  # noqa: E402


def count_gap(end, start):
    check(start > end >= 1, end, start)
    return start - end, (start - 1) // 255 == (end - 1) // 255


def opening(end, start):
    following = (start - 1) // 255 == (end - 1) // 255 + 1
    return following, following and (start - 1) % 255 + 1 <= 15


def verdict(day, target, old, threshold, today, held, goal, score):
    check(
        0 < goal <= held and 0 <= day <= today and threshold > 0, day, today, goal, held
    )
    if day != today:
        return "later"
    if old - score >= threshold:
        return "worse"
    return "refilled" if held - goal >= target else "wait"


def progress(status, goal, filled, remaining, actual):
    check(
        status in ("Active", "Paused", "Cancelled", "HorizonExpired", "Completed"),
        status,
    )
    check(
        goal == filled + remaining
        and actual == filled
        and goal > 0
        and 0 <= filled <= goal,
        status,
        goal,
        filled,
        remaining,
        actual,
    )
    check((status == "Completed") == (remaining == 0), status, goal, filled)


def plans(stem):
    # 每个计划末行的实成必须和 F31 一致，Terminal 以后不能再有改动。
    last = {}
    with stem.with_suffix(".plans").open() as fp:
        next(fp)
        for line in fp:
            d, t, i, o, _, p, _, side, q, f, left, status, held = line.split(",")
            i, o, p = map(int, (i, o, p))
            if not a.tracked(o, i):
                continue
            at = (int(d) - 1) * 255 + int(t)
            check(side == "Sell", line)
            if (o, p) in last:
                before = last[o, p]
                check(
                    before[0] < at
                    and before[4] in ("Active", "Paused")
                    and before[2] <= int(f),
                    before,
                    line,
                )
            last[o, p] = (at, int(q), int(f), int(left), status, int(held))
    return last


def prefix(lines, at):
    records = []
    for line in lines:
        if line.startswith("F31,"):
            _, d, t, _ = line.split(",", 3)
            if (int(d) - 1) * 255 + int(t) >= at:
                break
            records.append(line)
    return records


def common(job):
    root, arm, seed = job
    first = []
    prior = []
    for name in ("exit_fixed", "remember"):
        f = root / name / f"arm-{arm}" / f"{seed}.log"
        with f.open() as lines:
            rec = next(
                (
                    line.strip().split(",")[1:-1]
                    for line in lines
                    if line.startswith("M34,") and line.strip().split(",")[-2] == "1"
                ),
                None,
            )
        first.append(rec)
        with f.open() as lines:
            prior.append(prefix(lines, int(rec[0]) if rec else 6376))
    check(first[0] == first[1] and prior[0] and prior[0] == prior[1], arm, seed, first)
    row = first[0]
    return dict(
        arm=arm,
        seed=seed,
        prior_facts=len(prior[0]),
        at=row[0] if row else None,
        stock=a.CODES[int(row[1])] if row else None,
        owner=row[2] if row else None,
    )


def review(job):
    root, v, arm, seed, reference = job
    stem = root / v / f"arm-{arm}" / str(seed)
    enabled = int(v == "remember")
    # 复用 R32 对独立评分来源、账户可售股、逐笔交割和持仓的复核。
    if not reference:
        with TemporaryDirectory() as tmp:
            (Path(tmp) / "exit_noval").symlink_to(
                (root / v).resolve(), target_is_directory=True
            )
            rows, _, _ = a.audit((Path(tmp), "exit_noval", arm, seed))
    last = plans(stem)
    opened, orders, notices, signals, stop, steps = {}, {}, {}, {}, {}, {}
    byplan, series = defaultdict(list), defaultdict(list)
    with stem.with_suffix(".log").open() as fp:
        for line in fp:
            if line.startswith("F31,"):
                a.fact(line, orders, byplan)
            elif line.startswith(("M34,", "E32,", "P29,", "C33,", "T33,")):
                r = line.strip().split(",")
                t, i, o = map(int, r[1:4])
                k = (o, i, t)
                if not a.tracked(o, i):
                    check(r[0] == "P29", line)
                    continue
                if r[0] == "M34":
                    a.unique(notices, k, tuple(map(int, r[4:])))
                elif r[0] == "E32":
                    p, s, bar, h, sellable, q = map(int, r[5:])
                    a.unique(opened, k, (p, s, h, q))
                    series[o, i].append(t)
                elif r[0] == "P29":
                    a.unique(signals, k, (r[5], r[8], r[9]))
                elif r[0] == "T33":
                    a.unique(steps, k, int(r[5]))
                else:
                    a.unique(stop, (o, int(r[4])), t)
    check(
        len(last) == len(opened) and steps.keys() == opened.keys(),
        stem,
        len(last),
        len(opened),
    )
    stats = defaultdict(Counter)
    examples = []
    expected = set()
    for (o, i), starts in series.items():
        c = stats[i]
        c["accounts"] += 1
        c["max_starts"] = max(c["max_starts"], len(starts))
        prior = None
        done = None
        candidates = sorted(
            set(starts) | {t for x, y, t in notices if (x, y) == (o, i)}
        )
        for t in candidates:
            k = (o, i, t)
            if done and not reference:
                check(k in notices, stem, k, done)
            if k in notices:
                check(done is not None, k)
                expected.add(k)
                seq, d, goal, old, delta, today, h, q, now, defer, on = notices[k]
                check(
                    on == enabled and (seq, goal, old) == done[:3],
                    stem,
                    k,
                    done,
                    notices[k],
                )
                check(
                    (today - d) == (t - 1) // 255 - (done[3] - 1) // 255
                    and delta == 1000,
                    done,
                    k,
                    notices[k],
                )
                why = verdict(d, goal, old, delta, today, h, q, now)
                check(defer == int(why == "wait"), k, why, defer)
                check((k in opened) != bool(defer and on), k, notices[k])
                check(
                    signals[k]
                    == (str(now), str(h), "none" if defer and on else "Sell"),
                    k,
                    signals[k],
                    notices[k],
                )
                if k in opened:
                    check(opened[k][1:] == (now, h, q), k)
                if defer:
                    c["wait_reviews"] += 1
                    if on:
                        c["deferred"] += 1
                    if not c["recorded"] or (
                        seed == 7
                        and arm == 316
                        and i == 2
                        and ((o == 503 and t == 886) or (o == 517 and t == 167))
                    ):
                        examples.append(
                            dict(
                                version=v,
                                arm=arm,
                                seed=seed,
                                code=a.CODES[i],
                                owner=o,
                                done_plan=seq,
                                done_tick=done[3],
                                done_qty=done[4],
                                target=goal,
                                old_score=old,
                                review=t,
                                new_score=now,
                                held=h,
                                proposed=q,
                                proposed_target=h - q,
                                new_plan=opened[k][0] if k in opened else None,
                            )
                        )
                        c["recorded"] += 1
            if k not in opened:
                continue
            p, s, h, q = opened[k]
            end, goal, filled, left, status, held = last[o, p]
            check(
                t <= end
                and goal == q
                and q == h * abs(s) * steps[k] // 100_000_000 // 100 * 100,
                k,
                q,
                goal,
            )
            actual = sum(x["filled"] for x in byplan[o, p])
            progress(status, goal, filled, left, actual)
            check((status == "Cancelled") == ((o, p) in stop), k, status)
            if status == "Cancelled":
                check(stop[o, p] == end, k)
            c["starts"] += 1
            c["filled"] += filled
            c[status] += 1
            c["cancel_zero"] += int(status == "Cancelled" and filled == 0)
            if prior:
                previous, ended = prior
                gap, sameday = count_gap(ended, t)
                c["after_" + previous] += 1
                c["fast_" + previous] += int(gap <= 2)
                if previous == "Completed":
                    why = verdict(
                        (ended - 1) // 255,
                        done[1],
                        done[2],
                        1000,
                        (t - 1) // 255,
                        h,
                        q,
                        s,
                    )
                    c["same_day"] += int(sameday)
                    following, early = opening(ended, t)
                    c["next_day"] += int(following)
                    c["next_first15"] += int(early)
                    c["after_done_" + why] += 1
                    c["fast_wait"] += int(gap <= 2 and why == "wait")
                    c["wait_filled"] += filled * int(why == "wait")
            prior = (status, end)
            if status == "Completed":
                done = (p, h - q, s, end, filled)
        c["repeated"] += int(len(starts) > 1)
    for c in stats.values():
        check(
            c["starts"]
            == c["accounts"]
            + c["after_Cancelled"]
            + c["after_Completed"]
            + c["after_HorizonExpired"],
            c,
        )
        check(
            c["same_day"]
            == c["after_done_wait"] + c["after_done_worse"] + c["after_done_refilled"],
            c,
        )
        if enabled:
            check(c["after_done_wait"] == 0, c)
    check(expected == notices.keys(), stem, len(expected), len(notices))
    if not reference:
        for i, c in stats.items():
            row = next(x for x in rows if x["code"] == a.CODES[i])
            check(row["filled"] == c["filled"] and row["plans"] == c["starts"], row, c)
            c["down"] = row["down"]
            c["zero"] = row["zero"]
    return [
        dict(version=v, arm=arm, seed=seed, code=a.CODES[i], **c)
        for i, c in sorted(stats.items())
    ], examples


def main(root, out, reference):
    versions = ("exit_fixed",) if reference else ("exit_fixed", "remember")
    jobs = [
        (root, v, arm, s, reference)
        for v in versions
        for arm in (16, 316)
        for s in a.SEEDS
    ]
    print("14 路并行核验", len(jobs), "局", flush=True)
    with ProcessPoolExecutor(14) as pool:
        records = list(pool.map(review, jobs))
        if not reference:
            prefixes = list(
                pool.map(
                    common, [(root, arm, seed) for arm in (16, 316) for seed in a.SEEDS]
                )
            )
    rows = [row for rr, _ in records for row in rr]
    traces = [row for _, rr in records for row in rr]
    out.mkdir()
    if not reference:
        a.write(out / "prefix.csv", prefixes)
    fields = list(dict.fromkeys(k for row in rows for k in row if k != "recorded"))
    a.write(out / "seeds.csv", [{k: r.get(k, 0) for k in fields} for r in rows])
    if traces:
        a.write(out / "examples.csv", traces)
    totals = defaultdict(Counter)
    for r in rows:
        c = totals[r["version"], r["arm"]]
        for k in fields[4:]:
            if k == "max_starts":
                c[k] = max(c[k], r[k])
            else:
                c[k] += r.get(k, 0)
    a.write(
        out / "summary.csv",
        [dict(version=v, arm=arm, **c) for (v, arm), c in totals.items()],
    )


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:] == ["reference"])
