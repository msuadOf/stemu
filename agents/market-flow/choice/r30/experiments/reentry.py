"""用相同的清仓定义连接估值、入场与撤单三条轨迹。"""

from collections import Counter
from concurrent.futures import ProcessPoolExecutor
import csv
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(HERE / d) for d in ("trend", "tape")]
from batch import SEEDS, check, check_replay, publish, reference  # noqa: E402
from cycles import recover  # noqa: E402
from full import episode_status  # noqa: E402
from roster import STYLES  # noqa: E402


def validate(before, after):
    def initial(rows):
        m = {
            (r["seed"], r["owner"], r["code"]): (r["start"], r["reverse"]) for r in rows
        }
        check(len(m) == len(rows) and m, "重复或缺失账户证券对")
        return m

    check(initial(before) == initial(after), "开局仓位或趋势解读发生变化")


def cohort(rows, events):
    totals = Counter()
    for r in rows:
        totals.update(
            {
                k: r[k]
                for k in (
                    "exits",
                    "reentered",
                    "previous",
                    "new_plan_order",
                    "new_t_order",
                )
            }
        )
        for k in ("observations", "strong", "gate_below", "gate_pressure"):
            if k in r:
                totals[k] += r[k]
    phases = Counter(episode_status(e) for e in events)
    check(
        totals["exits"] == len(events) and totals["reentered"] == phases["bought"],
        phases,
        totals,
    )
    check(
        totals["reentered"]
        == totals["previous"] + totals["new_plan_order"] + totals["new_t_order"],
        totals,
    )
    check(totals["observations"] == totals["gate_below"] + totals["strong"], totals)
    return {
        k: totals[k]
        for k in (
            "exits",
            "reentered",
            "previous",
            "new_plan_order",
            "new_t_order",
            "observations",
            "strong",
            "gate_pressure",
        )
    } | {
        k: phases[k]
        for k in ("bought", "below", "unobserved", "no_plan", "plan_only", "not_filled")
    }


def horizon(rows, events):
    # 末日清仓无法跟踪一整天。只对前 24 日的清仓比较接下来恰好 255 拍的回补。
    def key(r):
        return r["seed"], r["owner"], r["code"]

    accounts = {key(r): r for r in rows}
    check(len(accounts) == len(rows), "账户证券重复")
    groups = {k: [] for k in accounts}
    for e in events:
        start, end = e["exit_tick"], e["entry_tick"]
        check(
            key(e) in groups
            and 0 < start <= 25 * 255
            and (end == 0 or start < end <= 25 * 255),
            e,
        )
        groups[key(e)].append((start, end))
    totals = Counter(accounts=len(accounts))
    for k, items in groups.items():
        items.sort()
        check(all(0 < a[1] < b[0] for a, b in zip(items, items[1:])), "清仓段重叠", k)
        full = [(start, end) for start, end in items if start <= 24 * 255]
        unfilled = sum(end == 0 for _, end in items)
        next_day = sum(0 < end <= ((start - 1) // 255 + 2) * 255 for start, end in full)
        r = accounts[k]
        check(
            (len(items), len(items) - unfilled, unfilled, len(full), next_day)
            == (
                r["exits"],
                r["reentered"],
                r["unfilled"],
                r["full_day"],
                r["next_day"],
            ),
            "回补分母或截止拍不一致",
            k,
        )
        totals.update(
            with_exit=int(bool(items)),
            unfilled=unfilled,
            full_day=len(full),
            next_day=next_day,
            within_255=sum(0 < end <= start + 255 for start, end in full),
            first_eligible=int(bool(full)),
            first_255=int(bool(full) and 0 < full[0][1] <= full[0][0] + 255),
        )
    return dict(totals)


def group(job):
    root, v, seed = job
    stem = root / "complete" / v / "arm-316" / str(seed)
    check_replay(stem, reference(root, v, 316, seed))
    # 这里只选沿用主线趋势分配的高价版本。recover 的 version 用来重算个人方向。
    return recover(stem.with_suffix(".log"), seed, "base", 316, True)


def main(root, out):
    versions = ("base", "value", "ask", "cross")
    print("20 路核对高价四组空仓后评分、委托、交割", flush=True)
    with ProcessPoolExecutor(20) as pool:
        jobs = {v: [pool.submit(group, (root, v, s)) for s in SEEDS] for v in versions}
        source = {v: [job.result() for job in tasks] for v, tasks in jobs.items()}
    rows = []
    seeds = []
    for v, sessions in source.items():
        accounts = [r for records, _, _ in sessions for r in records]
        events = [ev for _, episodes, _ in sessions for ev in episodes]
        check(len(accounts) == 27 * 25 * 5, v, len(accounts))
        if v == "base":
            original = accounts
        validate(original, accounts)
        for style in STYLES:
            people = [r for r in accounts if r["style"] == style]
            episodes = [r for r in events if r["style"] == style]
            rows.append(
                dict(
                    version="main" if v == "base" else v,
                    style=style,
                    **cohort(people, episodes),
                    **horizon(people, episodes),
                )
            )
            if style == "ActiveTrader":
                for seed in SEEDS:
                    group_rows = [r for r in people if r["seed"] == seed]
                    group_events = [r for r in episodes if r["seed"] == seed]
                    check(len(group_rows) == 25, v, seed)
                    seeds.append(
                        dict(
                            version=rows[-1]["version"],
                            seed=seed,
                            **cohort(group_rows, group_events),
                            **horizon(group_rows, group_events),
                        )
                    )
    with (HERE / "trend/results/full.csv").open() as f:
        old = {r["style"]: r for r in csv.DictReader(f) if r["arm"] == "316"}
    for r in rows:
        if r["version"] == "main":
            for field in (
                "exits",
                "reentered",
                "observations",
                "strong",
                "gate_pressure",
                "previous",
                "new_plan_order",
                "full_day",
                "next_day",
                "with_exit",
                "unfilled",
            ):
                check(
                    r[field] == int(old[r["style"]][field]), "主线明细未对齐", field, r
                )
    publish(out / "reentry.csv", rows)
    publish(out / "active-seeds.csv", seeds)
    print(
        "已核对",
        sum(n for sessions in source.values() for _, _, n in sessions),
        "次趋势解读",
        len(rows),
        "组",
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
