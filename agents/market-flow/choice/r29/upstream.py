"""按本拍实际观察、订单与成交逐户复核，保持缺买一和决策时点的差异。"""

import csv
import json
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

CODES = ("000812", "002156", "300260", "600101", "600610")
OWNERS = range(501, 526)
STYLES = {"DeepValue", "Growth", "Balanced", "Defensive", "ActiveTrader"}


def window(before, learned, allowed):
    if allowed or not 0 <= learned <= before:
        raise ValueError("空窗与候选不符")
    return "budget" if learned else "learn" if before else "upstream"


def combination(reasons):
    if not reasons:
        return "not_due"
    actual = set(reasons) - {"skip"}
    if not actual:
        return "attention"
    return "+".join(sorted(actual))


def split(reasons):
    group = combination(reasons)
    return "mixed" if "+" in group else group


def eligible(flags, dev, vel, last, anchor, bid, ask):
    return bool(
        not flags & 16
        and abs(dev) < 40
        and abs(vel) < 35
        and not bid
        and 0 < ask * 10000 <= min(last, anchor) * 9960
    )


def write(path, rows):
    if not rows:
        raise ValueError(f"空表 {path}")
    with path.open("w", newline="") as f:
        out = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        out.writeheader()
        out.writerows(rows)


def check_replay(stem, ref):
    for suffix in (".csv", ".plans", ".minute"):
        data = stem.with_suffix(suffix).read_bytes()
        if not data or data != ref.with_suffix(suffix).read_bytes():
            raise ValueError(f"回放不一致 {suffix} {ref}")

    def legs(p):
        with p.with_suffix(".log").open() as f:
            return [line for line in f if line.startswith(("O,", "L,"))]

    old = legs(ref)
    if not old or old != legs(stem):
        raise ValueError(f"逐笔或交割不一致 {ref}")


def put(d, k, v):
    if k in d:
        raise ValueError(f"重复记录 {k}")
    d[k] = v


def replay(root, v):
    folder = root / v / "trace"
    stem = folder / "2001"
    check_replay(stem, root / v / "control/2001")
    if v != "trial":
        loc = {"stress": "astra-r28/b/arm-317", "base": "astra-r26/bug/arm-316"}[v]
        check_replay(stem, root.parent / loc / "2001")
    due, styles, t0, scores, logged, revised, limits = {}, {}, {}, {}, {}, {}, {}
    applied, orders, new, filled = {}, {}, set(), Counter()
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if not line.startswith(
                ("U29,", "T29,", "P29,", "A29,", "O,", "Y,", "W28,")
            ):
                continue
            z = line.strip().split(",")
            if z[0] == "U29":
                tick, owner, seen, nxt = map(int, z[1:])
                if owner not in OWNERS or seen not in (0, 1) or nxt <= tick:
                    raise ValueError(line)
                put(due, (tick, owner), seen)
            elif z[0] == "O":
                day, t, i = map(int, z[1:4])
                tick = (day - 1) * 255 + t
                if z[4] == "N" and z[6] == "B":
                    new.add((tick, i))
                    if z[5] == "T":
                        put(orders, (tick, i, int(z[8])), int(z[7]))
                elif z[4] != "N" and z[5] == "T":
                    filled[(day - 1) * 255 + int(z[10]), i, int(z[8])] += int(z[7])
            else:
                key = tick, i, o = tuple(map(int, z[1:4]))
                if z[0] == "T29":
                    style = z[4].removeprefix("Institution(").removesuffix(")")
                    if style not in STYLES or styles.setdefault(o, style) != style:
                        raise ValueError(line)
                    put(t0, key, (z[5], *map(int, z[6:])))
                elif z[0] == "P29":
                    put(scores, key, z[4])
                elif z[0] == "A29":
                    put(applied, key, (int(z[4]), int(z[5])))
                elif z[0] == "Y":
                    put(logged, key, int(z[5]))
                    put(revised, key, int(z[-1]))
                elif z[0] == "W28":
                    put(limits, key, int(z[-1]))
    observe = {
        (t, i, o)
        for (t, o), seen in due.items()
        if seen and 16 <= (t - 1) % 255 + 1 <= 252
        for i in range(5)
    }
    if (
        t0.keys() != observe
        or not observe <= scores.keys()
        or set(styles) != set(OWNERS)
    ):
        raise ValueError(
            f"观察链不齐 {len(t0)} {len(observe)} {len(scores)} {list(observe - t0.keys())[:2]}"
        )
    if not applied.keys() <= observe or (v != "trial" and applied):
        raise ValueError("额外的折价信号不属于实验观察")
    candidates = {}
    effect = Counter()
    hits = Counter()
    for k, data in t0.items():
        reason, flags, dev, vel, last, anchor, bid, ask, floor, n, remaining, q = data
        if scores[k] != styles[k[2]] or (q > 0) != (reason in ("dip", "narrow")):
            raise ValueError(k)
        if q:
            candidates[k] = q
        initial = applied[k][0] if k in applied else dev
        possible = eligible(flags, initial, vel, last, anchor, bid, ask)
        if v == "trial" and possible != (k in applied):
            raise ValueError(f"候选应用范围错误 {k}")
        if k in applied and (dev != applied[k][1] or dev > -40):
            raise ValueError(f"实际信号异常 {k}")
        if possible:
            effect.update(
                eligible=1,
                clear=int(not flags & 15),
                floor=int(ask == floor),
                after=int(n > 0),
                offers=int(q > 0),
                quantity=orders.get(k, 0),
                fills=filled[k],
            )
            hits[reason] += 1
    if v == "stress":
        if (
            candidates != logged
            or logged.keys() != limits.keys()
            or {k: q for k, q in limits.items() if q} != orders
        ):
            raise ValueError("候选、学习、预算、申报不一致")
    elif logged or limits or candidates != orders:
        raise ValueError("主线候选与申报不一致")
    if any(q > orders.get(k, 0) for k, q in filled.items()):
        raise ValueError("成交超过实际申报")
    windows, causes, by = [], [], Counter()
    total, gaps, all_rows = 0, 0, 0
    all_style = Counter()
    combinations = Counter()
    observations = Counter()
    flags_by_reason = Counter()
    with stem.with_suffix(".minute").open() as f:
        for x in csv.DictReader(f):
            t = int(x["tick"])
            if not 16 <= t <= 252:
                continue
            tick = (int(x["day"]) - 1) * 255 + t
            i = CODES.index(x["code"])
            total += 1
            if x["bid"]:
                continue
            gaps += 1
            if (tick, i) in new or int(x["qty"]):
                continue
            keys = [(tick, i, o) for o in OWNERS]
            cat = window(
                sum(candidates.get(k, 0) for k in keys),
                sum(revised.get(k, 0) for k in keys),
                sum(limits.get(k, 0) for k in keys),
            )
            windows.append(dict(tick=tick, stock=i, window=cat))
            if cat != "upstream":
                continue
            counts = Counter()
            reasons = []
            observed = clear = 0
            for k in keys:
                o = k[2]
                if k not in observe:
                    reason = "skip" if (tick, o) in due else "not_due"
                    if reason == "skip":
                        reasons.append(reason)
                else:
                    (
                        reason,
                        flags,
                        dev,
                        vel,
                        last,
                        anchor,
                        bid,
                        ask,
                        floor,
                        n,
                        cash,
                        q,
                    ) = t0[k]
                    reasons.append(reason)
                    observed += 1
                    start = applied[k][0] if k in applied else dev
                    edge = eligible(flags, start, vel, last, anchor, bid, ask)
                    clear += int(edge and not flags & 15)
                    flags_by_reason[reason, flags] += 1
                    observations.update(
                        edge=int(edge),
                        unpaused=int(edge and not flags & 15),
                        paused=int(bool(flags & 15)),
                        floor=int(ask == floor and not bid),
                    )
                counts[reason] += 1
                all_style[styles[o], reason] += 1
                by[o, i, reason] += 1
                all_rows += 1
            combinations[combination(reasons)] += 1
            causes.append(
                dict(
                    tick=tick,
                    stock=i,
                    category=split(reasons),
                    observed=observed,
                    clear_edge=clear,
                    details=json.dumps(counts, sort_keys=True, separators=(",", ":")),
                )
            )
    freq = Counter(r["window"] for r in windows)
    if (
        total != 29625
        or len(causes) * 25 != all_rows
        or (
            v == "stress"
            and (gaps != 6483 or freq != Counter(upstream=5914, learn=133, budget=285))
        )
    ):
        raise ValueError(f"分母有误 {total} {gaps} {freq}")
    write(folder / "causes.csv", causes)
    write(
        folder / "combinations.csv",
        [dict(reasons=k, minutes=n) for k, n in combinations.most_common()],
    )
    write(
        folder / "style.csv",
        [dict(style=s, reason=r, count=n) for (s, r), n in sorted(all_style.items())],
    )
    write(
        folder / "by_owner.csv",
        [
            dict(owner=o, stock=CODES[i], style=styles[o], reason=r, count=n)
            for (o, i, r), n in sorted(by.items())
        ],
    )
    write(
        folder / "flags.csv",
        [
            dict(reason=r, flags=m, count=n)
            for (r, m), n in sorted(flags_by_reason.items())
        ],
    )
    out = dict(
        version=v,
        gaps=gaps,
        windows=freq,
        minutes=Counter(r["category"] for r in causes),
        clear_minutes=sum(r["clear_edge"] > 0 for r in causes),
        observations=observations,
        decisions=Counter(
            {
                r: sum(n for (_, k), n in all_style.items() if k == r)
                for _, r in all_style
            }
        ),
        all_edges=effect,
        branches=hits,
    )
    (folder / "summary.json").write_text(
        json.dumps(out, indent=2, sort_keys=True) + "\n"
    )
    write(folder / "windows.tmp", windows)
    (folder / "windows.tmp").replace(folder / "windows.csv")
    print(out, flush=True)


if __name__ == "__main__":
    root = Path(sys.argv[1])
    versions = sys.argv[2:]
    with ProcessPoolExecutor(len(versions)) as pool:
        jobs = [pool.submit(replay, root, v) for v in versions]
        for job in jobs:
            job.result()
