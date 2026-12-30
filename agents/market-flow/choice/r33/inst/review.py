"""在 R32 成交、持仓和交割对账之上，复核机构减仓步幅与旧单终止。"""

import sys
from bisect import bisect_left
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r32/exit"))
import exit_audit as a  # noqa: E402
from exit_audit import check  # noqa: E402


ARMS = (
    "base",
    "exit_noval",
    "trim_step",
    "stale_plan",
    "exit_fixed",
    "withdraw_stress",
    "risk_stress",
)


def quantity(held, score, step):
    check(held > 0 and -10000 <= score < 0 and 0 <= step <= 10000, held, score, step)
    q = held * abs(score) * step // 100000000
    return held if q == held else q // 100 * 100


def valid_signal(old, now, cut, delta):
    return now is not None and (now >= 0 or (-cut < now and now - old >= delta))


def cancelled(order, owner, stock, plan, t):
    r = order
    check(
        (r["owner"], r["stock"], r["plan"], r["side"]) == (owner, stock, plan, "Sell")
        and r["tick"] < t == r["end"]
        and r["reason"] == "Voluntary"
        and r["qty"] > r["filled"],
        order,
        t,
    )
    return r["qty"] - r["filled"]


def reopened(starts, t):
    k = bisect_left(starts, t)
    if k == len(starts):
        return None
    check(starts[k] > t, starts, t)
    return starts[k] - t


def inspect(job):
    root, v, arm, seed = job
    trim = v in ("trim_step", "exit_fixed")
    stale = v in ("stale_plan", "exit_fixed", "withdraw_stress", "risk_stress")
    # R32 只接受 base 和 exit_noval 两个名字。五个增量臂都开启 R32_EXIT，
    # 在每个进程的独立临时目录下只读映射同一份数据，复用原有全部断言。
    with TemporaryDirectory() as tmp:
        name = "base" if v == "base" else "exit_noval"
        (Path(tmp) / name).symlink_to((root / v).resolve(), target_is_directory=True)
        rows, _, _ = a.audit((Path(tmp), name, arm, seed))
    counts = {r["code"]: Counter() for r in rows}
    orders, by_plan = {}, defaultdict(list)
    signal, details, stopped = {}, {}, {}
    starts, params, plans = defaultdict(list), {}, {}
    opening_shares, plan_sales = {}, Counter()
    with (root / v / f"arm-{arm}" / f"{seed}.log").open() as f:
        for line in f:
            if line.startswith("I,"):
                r = line.rstrip().split(",")
                if r[4] == "Inst" and a.tracked(int(r[5]), int(r[3])):
                    a.unique(opening_shares, (int(r[5]), int(r[3])), int(r[8]))
            elif line.startswith("F31,"):
                a.fact(line, orders, by_plan)
            elif line.startswith(("P29,", "C33,", "T33,", "E32,")):
                r = line.rstrip().split(",")
                tag = r[0]
                t, i, o = map(int, r[1:4])
                if not a.tracked(o, i):
                    check(tag == "P29", line)
                    continue
                k = t, i, o
                if tag == "P29":
                    score = None if r[5] in ("outside", "insufficient") else int(r[5])
                    a.unique(signal, k, (score, int(r[7]), r[9]))
                    if score is not None and score >= int(r[7]) and r[9] == "Sell":
                        c = counts[a.CODES[i]]
                        c["contrary_reviews"] += 1
                        c["contrary_continuous"] += int(16 <= (t - 1) % 255 + 1 <= 252)
                elif tag == "T33":
                    a.unique(params, (o, int(r[4])), (t, i, int(r[5])))
                elif tag == "E32":
                    p, score, cut, held, available, q = map(int, r[5:])
                    a.unique(plans, (o, p), (t, i, score, cut, held, q))
                    starts[o, i].append(t)
                else:
                    check(stale, line)
                    a.unique(stopped, k, tuple(map(int, r[4:])))
    check(plans.keys() == params.keys(), v, arm, seed)
    for (o, p), (t, i, score, cut, held, q) in plans.items():
        pt, pi, step = params[o, p]
        check((pt, pi) == (t, i), o, p)
        if trim:
            check(q == quantity(held, score, step), q, held, score, step)
        c = counts[a.CODES[i]]
        c["target_qty"] += q
        c["target_bp_sum"] += q * 10000 // held
        c["target_bp_max"] = max(c["target_bp_max"], q * 10000 // held)
        fills = sum(x["filled"] for x in by_plan[o, p])
        plan_sales[o, i] += fills
        c["completed"] += int(fills == q)
    for (o, i), n in opening_shares.items():
        c = counts[a.CODES[i]]
        c["repeated"] += int(len(starts[o, i]) >= 2)
        c["plans_max"] = max(c["plans_max"], len(starts[o, i]))
        c["sold_half"] += int(n > 0 and plan_sales[o, i] * 2 >= n)
        c["sold_all"] += int(n > 0 and plan_sales[o, i] >= n)
    for r in rows:
        check(
            r.get("filled", 0)
            == sum(q for (o, i), q in plan_sales.items() if a.CODES[i] == r["code"]),
            r,
        )
    # D29 形成早于 C33。有实际终止才回看这些拍的打分，避免保留全部分量。
    if stopped:
        with (root / v / f"arm-{arm}" / f"{seed}.log").open() as f:
            for line in f:
                if line.startswith("D29,"):
                    r = line.rstrip().split(",")
                    k = tuple(map(int, r[1:4]))
                    if k in stopped:
                        a.unique(
                            details,
                            k,
                            a.blend(
                                [int(x) if x else None for x in r[4:9]],
                                list(map(int, r[9:14])),
                            ),
                        )
    examples = []
    closed = set()
    for (t, i, o), (p, old, delta, oid) in sorted(stopped.items()):
        start, stock, initial, cut, held, q = plans[o, p]
        score, bar, side = signal[t, i, o]
        check(
            stock == i
            and start < t
            and cut == bar
            and side == "none"
            and (o, p) not in closed,
            (t, i, o),
            p,
            side,
        )
        closed.add((o, p))
        check(
            old == initial
            and valid_signal(old, score, cut, delta)
            and (v not in ("withdraw_stress", "risk_stress") or score >= 0)
            and details[t, i, o] == score,
            t,
            i,
            o,
            p,
            initial,
            old,
            score,
        )
        check(
            all(
                x["tick"] < t and (x["filled"] == x["qty"] or 0 < x["end"] <= t)
                for x in by_plan[o, p]
            ),
            t,
            i,
            o,
            p,
        )
        gap = reopened(starts[o, i], t)
        c = counts[a.CODES[i]]
        c["stops"] += 1
        c["stop_buy"] += int(score >= cut)
        c["stop_weak"] += int(score < 0)
        c["reopen"] += int(gap is not None)
        c["reopen2"] += int(gap is not None and gap <= 2)
        if oid:
            unfilled = cancelled(orders[oid], o, i, p, t)
            c["cancel"] += 1
            c["cancel_qty"] += unfilled
            if c["cancel"] == 1 or (arm, seed, o, i) == (316, 7, 523, 3):
                examples.append(
                    dict(
                        version=v,
                        arm=arm,
                        seed=seed,
                        code=a.CODES[i],
                        owner=o,
                        plan=p,
                        start=start,
                        held=held,
                        target=q,
                        old=old,
                        tick=t,
                        current=score,
                        order=oid,
                        released=unfilled,
                        reopen_gap=gap,
                    )
                )
    for r in rows:
        r["version"] = v
        r.update(counts[r["code"]])
    return rows, examples


def main(root, out):
    jobs = [(root, v, arm, s) for v in ARMS for arm in (16, 316) for s in a.SEEDS]
    rows = []
    examples = []
    print("14 路复核 98 局信号、开仓、逐笔、撤余与交割", flush=True)
    with ProcessPoolExecutor(14) as pool:
        for result, cases in pool.map(inspect, jobs):
            rows.extend(result)
            examples.extend(cases)
    out.mkdir()
    fields = list(dict.fromkeys(k for r in rows for k in r))
    a.write(out / "seeds.csv", [{k: r.get(k, 0) for k in fields} for r in rows])
    if examples:
        a.write(out / "examples.csv", examples)
    totals = defaultdict(Counter)
    for r in rows:
        c = totals[r["version"], r["arm"], r["code"]]
        for k in fields[4:]:
            if k in ("streak", "touch_streak", "target_bp_max", "plans_max"):
                c[k] = max(c[k], r.get(k, 0))
            elif k != "last_bp":
                c[k] += r.get(k, 0)
    a.write(
        out / "summary.csv",
        [dict(version=v, arm=arm, code=i, **c) for (v, arm, i), c in totals.items()],
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
