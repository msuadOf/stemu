"""核验两处首次分叉和另外十二局完整回放。动量统计按真实受理和终止。"""

import json
import sys
from itertools import zip_longest
from market import Path, SEEDS, ProcessPoolExecutor, check_replay, write


def prefix(a, b):
    n = 0
    for x, y in zip_longest(a, b):
        if x != y:
            return n, x, y
        n += 1
    return n, None, None


def turns(actions):
    n = 0
    last = {}
    for t, o, i, side in actions:
        if (o, i) in last:
            old, prev = last[o, i]
            n += int(
                (old - 1) // 255 == (t - 1) // 255 and t - old <= 2 and side != prev
            )
        last[o, i] = t, side
    return n


def count(facts):
    actions = []
    ids = set()
    cancels = 0
    for line in facts:
        if '"Momentum"' not in line and '"Terminated"' not in line:
            continue
        _, d, t, s = line.split(",", 3)
        r = json.loads(s)
        if "Submitted" in r:
            x = r["Submitted"]
            if x["motive"] == {"Hot": {"style": "Momentum"}}:
                ids.add(x["order"])
                actions.append(
                    ((int(d) - 1) * 255 + int(t), x["account"], x["code"], x["side"])
                )
        elif "Terminated" in r:
            x = r["Terminated"]
            if x["order"] in ids and x["reason"] == "Voluntary":
                cancels += 1
    return len(actions), cancels, turns(actions)


def audit(job):
    root, a, s = job
    stems = [root / v / f"arm-{a}" / str(s) for v in ("base", "sole")]
    target = {
        (16, 13): (8, 231, "526", "29300"),
        (16, 2001): (21, 45, "530", "43500"),
    }.get((a, s))

    def facts(stem):
        with stem.with_suffix(".log").open() as f:
            return [x for x in f if x.startswith("F31,")]

    old, new = map(facts, stems)
    n, x, y = prefix(old, new)
    if not n:
        raise ValueError("缺共同序列")
    if target:
        d, t, o, q = target
        if not all(r and r.startswith(f"F31,{d},{t},") for r in (x, y)):
            raise ValueError((a, s, x, y))
        r = json.loads(x.split(",", 3)[3])["Terminated"]
        if (r["account"], r["code"], r["qty"], r["reason"]) != (o, 2, q, "Voluntary"):
            raise ValueError(r)
    else:
        if x or y:
            raise ValueError((a, s, x, y))
        check_replay(*stems)
    row = dict(
        arm=a,
        seed=s,
        common=n,
        first_day=target[0] if target else "",
        first_tick=target[1] if target else "",
    )
    for name, seq in (("base", old), ("sole", new)):
        for k, val in zip(("orders", "cancel", "turn"), count(seq), strict=True):
            row[f"{name}_{k}"] = val
    return row


if __name__ == "__main__":
    print("14 路逐笔查首个分叉", flush=True)
    with ProcessPoolExecutor(14) as p:
        write(
            Path(sys.argv[2]),
            list(
                p.map(
                    audit, [(Path(sys.argv[1]), a, s) for a in (16, 316) for s in SEEDS]
                )
            ),
        )
