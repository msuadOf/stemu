"""R23 对 R22 统一等待与学习候选的同步追价账户做风格和重报核对。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r20.metrics.metrics import CODES, SEEDS, ARMS, write  # noqa: E402


def inspect_events(events, lines, style):
    attempts = {}
    for line in lines:
        if not line.startswith(("X,A,", "X,W,")):
            continue
        _, kind, t, i, owner, _, buy, *_ = line.strip().split(",")
        key = int(t), int(i), int(owner), {"0": "S", "1": "B"}[buy]
        if key in attempts:
            raise ValueError(f"同拍同向重报不唯一 {key}")
        attempts[key] = kind
    out = []
    for event in events:
        ids = list(map(int, event["chasing_ids"].split("/")))
        if (
            len(set(ids)) != int(event["chasing"])
            or len(ids) != len(set(ids))
            or not set(ids) <= style.keys()
        ):
            raise ValueError(f"追价户不完整或重复 {event}")
        t = (int(event["day"]) - 1) * 255 + int(event["tick"])
        actions = [
            attempts.get((t, CODES.index(event["code"]), owner, event["side"]))
            for owner in ids
        ]
        out.append(
            dict(
                side=event["side"],
                group="/".join(sorted(style[owner] for owner in ids)),
                paid=actions.count("A"),
                wait=actions.count("W"),
            )
        )
    return out


def scan(job):
    d, arm, seed, events = job
    stem = d / f"arm-{arm}" / str(seed)
    profiles = {}
    with stem.with_suffix(".plans").open() as f:
        for r in csv.DictReader(f):
            if profiles.setdefault(int(r["owner"]), r["style"]) != r["style"]:
                raise ValueError(f"风格不一致 {stem}")
    with stem.with_suffix(".log").open() as f:
        return arm, inspect_events(events, f, profiles)


def run(root):
    by_seed = defaultdict(list)
    with (root / "risk-results/events.csv").open() as f:
        for r in csv.DictReader(f):
            if int(r["chasing"]) >= 2:
                by_seed[int(r["arm"]), int(r["seed"])].append(r)
    jobs = [(root, a, s, by_seed[a, s]) for a in ARMS for s in SEEDS]
    groups = defaultdict(Counter)
    with ProcessPoolExecutor(24) as pool:
        for a, rows in pool.map(scan, jobs):
            for r in rows:
                for name in ("all", r["group"]):
                    groups[a, r["side"], name].update(
                        dict(
                            events=1,
                            paid=int(r["paid"] > 0),
                            paired_paid=int(r["paid"] >= 2),
                            wait=int(r["wait"] > 0),
                            neither=int(not (r["paid"] or r["wait"])),
                        )
                    )
    with (root / "risk-results/summary.csv").open() as f:
        for r in csv.DictReader(f):
            if r["code"] == "all":
                for side, prefix in (("B", "buy"), ("S", "sell")):
                    if groups[int(r["arm"]), side, "all"]["events"] != int(
                        r[prefix + "_chase_sync"]
                    ):
                        raise ValueError(f"同步次数不守恒 {side} {r}")
    write(
        root / "sync.csv",
        [dict(arm=a, side=s, group=g, **v) for (a, s, g), v in sorted(groups.items())],
    )


if __name__ == "__main__":
    run(Path(sys.argv[1]))
