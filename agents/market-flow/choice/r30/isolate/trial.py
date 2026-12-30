"""每个基线零成交日单独从头重放，核对干预前完整历史与唯一一次撤单请求。"""

import csv
import os
from pathlib import Path
import subprocess
from concurrent.futures import ProcessPoolExecutor
import sys
from focus import decide, receipt_prefix

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tape"))
from orders import check, read_tape  # noqa: E402
from batch import SEEDS, publish, check_replay  # noqa: E402


def event_id(day, rec):
    return f"{(day - 1) * 255 + rec['tick']},{rec['order']}"


def first_reentry(rows, original, tick):
    return next(
        (
            r
            for r in rows
            if r["tick"] > tick
            and r["source"] == "P"
            and all(r[k] == original[k] for k in ("account", "plan", "side", "day"))
        ),
        None,
    )


def saved_before(lines, day, tick):
    it = iter(lines)
    yield next(it)
    for line in it:
        d, t, _ = line.split(",", 2)
        if (int(d), int(t)) >= (day, tick):
            return
        yield line


def read_prefix(stem, day, tick):
    with stem.with_suffix(".plans").open() as f:
        yield from saved_before(f, day, tick)
    with stem.with_suffix(".csv").open() as f:
        yield next(f)
        for _ in range((day - 1) * 5):
            yield next(f)
    with stem.with_suffix(".minute").open() as f:
        yield next(f)
        for line in f:
            d, _, _, t, _ = line.split(",", 4)
            if (int(d), int(t)) >= (day, tick):
                break
            yield line
    with stem.with_suffix(".log").open() as f:
        yield from receipt_prefix(f, day, tick)


def cases(root, arm, seed):
    stem = root / "complete" / "base" / f"arm-{arm}" / str(seed)
    with stem.with_suffix(".csv").open() as f:
        bars = [row for row in csv.DictReader(f) if row["code"] == "600101"]
    check(len(bars) == 25, stem)
    if all(int(bar["qty"]) > 0 for bar in bars):
        return []
    with stem.with_suffix(".log").open() as f:
        records = [line for line in f if line.startswith("CR30,")]
    jobs = []
    for day, b in enumerate(bars, 1):
        if int(b["qty"]) == 0:
            jobs.append((arm, seed, day, b["date"], decide(records, day)))
    return jobs


def read_choices(stem):
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("CR30,") and line.strip().endswith(",1"):
                item = line.strip().split(",")
                yield f"{item[1]},{(int(item[2]) << 32) | int(item[5])}"


def run(root, job, verify):
    arm, seed, day, date, rec = job
    item = dict(arm=arm, seed=seed, day=day, date=date)
    if rec is None:
        return {**item, "result": "not_eligible"}
    reference = root / "complete" / "base" / f"arm-{arm}" / str(seed)
    folder = root / "isolate" / f"{arm}-{seed}-{day}"
    if not verify:
        folder.mkdir()
    key = event_id(day, rec) if rec != "off" else "off"
    stem = folder / str(seed)
    env = dict(
        os.environ,
        R20=str(arm + 1),
        R30_TREND="main",
        R30_CROSS="main",
        R30_VALUE="main",
        R30_DETAIL="1",
        R29_TRACE="1",
        R30_ROSTER="1",
        R30_REPLAY=key,
    )
    if not verify:
        with (
            stem.with_suffix(".csv").open("xb") as out,
            stem.with_suffix(".log").open("xb") as err,
        ):
            subprocess.run(
                [root / "run/isolate", str(seed), "25", stem.with_suffix(".minute")],
                stdout=out,
                stderr=err,
                check=True,
                env=env,
                timeout=275,
            )
    choices = list(read_choices(stem))
    if key == "off":
        check_replay(stem, reference)
        check(not choices, choices)
        check(
            list(read_prefix(stem, 26, 1)) == list(read_prefix(reference, 26, 1)),
            stem,
            "关闭开关后的受理明细不一致",
        )
        return
    check(choices == [key], stem, choices, key)
    tick = rec["tick"]
    check(
        list(read_prefix(stem, day, tick)) == list(read_prefix(reference, day, tick)),
        stem,
        "干预前路径有差异",
    )
    # 除了前缀，再比较该订单的上下文，避免在另一种盘口复核同一编号。
    with stem.with_suffix(".log").open() as f:
        chosen = next(
            x for x in f if x.startswith("CR30,") and x.strip().endswith(",1")
        )
    check(decide([chosen.strip()[:-1] + "0"], day) == rec, rec, chosen)
    rows, daily = read_tape(stem)
    subset = [r for r in rows if r["day"] == day]
    publish(folder / "orders.csv", subset)
    (old,) = [r for r in subset if r["order"] == rec["order"]]
    check(
        old["source"] == "P"
        and old["account"] == rec["account"]
        and int(old["plan"]) == rec["plan"]
        and old["side"] == rec["side"]
        and old["price"] == rec["price"]
        and old["qty"] == rec["qty"],
        rec,
        old,
    )
    stopped = old["reason"] == "Voluntary" and old["closed_at"] == tick
    if stopped:
        check(old["remaining"] == old["qty"], old)
    first = first_reentry(subset, old, tick)
    same = [
        r
        for r in subset
        if r["tick"] > tick
        and r["account"] == old["account"]
        and r["plan"] == old["plan"]
        and r["side"] == old["side"]
        and r["source"] == "P"
    ]
    fills = sum(r["qty"] - r["remaining"] for r in same)
    first_fill = None
    with stem.with_suffix(".minute").open() as f:
        seen = [
            x
            for x in csv.DictReader(f)
            if x["code"] == "600101" and int(x["day"]) == day and int(x["qty"])
        ]
        if seen:
            first_fill = int(seen[0]["tick"])
            check(first_fill >= tick, stem)
    two = sum(int(r["buy"]) > 0 and int(r["sell"]) > 0 for r in seen)
    result = (
        "not_cancelled"
        if not stopped
        else "filled"
        if fills
        else "requoted"
        if first
        else "no_requote"
    )
    print(job[:3], key, result, fills, daily[day - 1]["volume"], flush=True)
    return {
        **item,
        **rec,
        "result": result,
        "end": old["reason"],
        "new_tick": first["tick"] if first else "",
        "new_price": first["price"] if first else "",
        "new_qty": first["qty"] if first else "",
        "same_plan_qty": fills,
        "same_plan_aggressive": sum(r["aggressive"] for r in same),
        "volume": daily[day - 1]["volume"],
        "first_trade": first_fill or "",
        "two": two,
    }


def main(root, arm, verify):
    check(arm in (16, 316), arm)
    folder = root / "isolate"
    folder.mkdir(exist_ok=True)
    with ProcessPoolExecutor(16) as pool:
        futures = [pool.submit(cases, root, arm, s) for s in SEEDS]
        jobs = [r for future in futures for r in future.result()]
        check(len(jobs) == {16: 4, 316: 42}[arm], arm, len(jobs))
        print(
            arm,
            "零成交日",
            len(jobs),
            "具备实际机会",
            sum(bool(x[-1]) for x in jobs),
            flush=True,
        )
        controls = [
            pool.submit(run, root, (arm, s, 0, "", "off"), verify) for s in (503, 2001)
        ]
        futures = [pool.submit(run, root, j, verify) for j in jobs]
        for f in controls:
            f.result()
        rows = [f.result() for f in futures]
    fields = list(dict.fromkeys(k for r in rows for k in r))
    publish(
        folder / f"arm-{arm}.csv",
        [{k: r[k] if k in r else "" for k in fields} for r in rows],
    )


if __name__ == "__main__":
    check(sys.argv[3:] in ([], ["--verify"]), "只支持 --verify 复验已有轨迹")
    main(Path(sys.argv[1]), int(sys.argv[2]), len(sys.argv) == 4)
