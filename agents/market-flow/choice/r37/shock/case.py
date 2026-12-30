"""对照 300260 旧种子和留出样本各自的同日同拍。各版本只记录真实发生的决策。"""

import csv
import sys
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor

from shock import attribution, check, floor, parse, write


def trajectory(rows):
    start = int(rows[0]["prev"])
    last = start
    streak = worst = lower = 0
    for r in rows:
        check(r["code"] == "300260" and int(r["prev"]) == last, r, last)
        price = int(r["close"])
        streak = streak + 1 if price < last else 0
        worst = max(worst, streak)
        lower += price == int(r["lower"])
        last = price
    return dict(start=start, end=last, decline=worst, lower_close=lower)


def step(line, last):
    # 只分解相邻实成价格的净变化。角色来自此次成交主动单，不推断此前谁撤走了流动性。
    x = line.split(",")
    tick, side, price = int(x[2]), x[4], int(x[12])
    check(x[3] == "2" and min(last, price) > 0, line)
    if side == "A":
        check(tick in (10, 255), line)
        phase = "opening" if tick == 10 else "closing"
    else:
        check(side in ("B", "S") and 16 <= tick <= 252, line)
        phase = side + "_" + x[5 if side == "B" else 6]
    return phase, price - last


def sample(job):
    root, v, a, s, day, tick, account = job
    f = root / v / f"arm-{a}" / str(s)
    with f.with_suffix(".csv").open() as inp:
        rows = [r for r in csv.DictReader(inp) if r["code"] == "300260"]
    check(len(rows) == 25, job)
    t = (day - 1) * 255 + tick
    snap = urge = r = None
    prints = []
    last = int(rows[0]["prev"])
    movement = dict.fromkeys(
        "opening closing B_R S_R B_T S_T B_P S_P B_H S_H".split(), 0
    )
    with f.with_suffix(".log").open() as inp:
        for line in inp:
            if line.startswith(f"H31,{t},"):
                x = line.split(",")
                if x[3] == "2":
                    q = int(x[9]), int(x[10]), float(x[19]), int(x[13]), int(x[7])
                    check(snap is None or snap == q, q, snap)
                    snap = q
            elif line.startswith(f"W36,{t},{account},2,recall,"):
                check(urge is None, line)
                urge = float(line.split(",")[9])
            elif line.startswith(f"R31,{t},{account},"):
                row = parse(line)
                if row.code == 2:
                    check(r is None, r, row)
                    r = row
            elif line.startswith("O,"):
                x = line.split(",")
                if x[3] != "2" or x[4] == "N":
                    continue
                phase, delta = step(line, last)
                movement[phase] += delta
                last += delta
                if (
                    int(x[1]) == day
                    and int(x[2]) == tick
                    and x[4] == "S"
                    and int(x[9]) == account
                ):
                    prints.append((int(x[12]), int(x[7])))
    check(
        last == int(rows[-1]["close"]) == int(rows[0]["prev"]) + sum(movement.values()),
        job,
    )
    check(snap is not None, job)
    risk = r and r.want < 0 and r.reason == "PositionRisk" and r.intents
    label = attribution(v, s, r, urge, snap) if risk else ""
    expected = (
        floor(r.quote, snap[3], r.ask, r.chase) if risk and 0 < r.quote <= r.bid else ""
    )
    if v == "wait_adapt" and s == 2001:
        check(
            prints == [(2867, 600)] and label == "extra" and expected == 3204,
            job,
            prints,
        )
    if v == "wait_budget" and s == 1397048164:
        check(
            prints == [(7734, 400)] and label == "plain" and expected == 8770,
            job,
            prints,
        )
    return dict(
        version=v,
        arm=a,
        seed=s,
        day=day,
        tick=tick,
        account=account,
        last=snap[3],
        bid=snap[0],
        ask=snap[1],
        reason=r.reason if r else "",
        submitted=r.intents if r else "",
        limit=r.limit if r else "",
        recall=urge,
        attribution=label,
        static_floor=expected,
        prints="|".join(f"{price}x{qty}" for price, qty in prints),
        **trajectory(rows),
        **movement,
    )


if __name__ == "__main__":
    root = Path(sys.argv[1])
    jobs = [
        (root / "old", v, 16, 2001, 2, 74, 230)
        for v in ("wait_adapt", "wait_budget", "cost_wait")
    ]
    jobs += [
        (root, v, 316, 1397048164, 15, 58, 381)
        for v in (
            "base",
            "cage_wide10",
            "wait_adapt",
            "wait_budget",
            "intent_hold",
            "tech_div",
            "combo",
            "cost_wait",
            "cost_combo",
        )
    ]
    print(len(jobs), "路对照旧样本与留出样本的宽盘口决策", flush=True)
    with ProcessPoolExecutor(len(jobs)) as pool:
        write(Path(sys.argv[2]), list(pool.map(sample, jobs)))
