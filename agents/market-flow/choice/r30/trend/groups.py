"""按实际亏损反应与五日偏好交叉拆分 ActiveTrader 的清仓回合。"""

import csv
import sys
from collections import Counter, defaultdict
from pathlib import Path

from cycles import Episode, summarize
from roster import MODES, OWNERS, SEEDS, expected, write


def classify(r):
    v, arm = r["version"], int(r["arm"])
    p = expected(int(r["seed"]), int(r["owner"]), MODES[v])
    if (
        arm not in (16, 316)
        or p["style"] != "ActiveTrader"
        or p["style"] != r["style"]
        or p["reverse"] != int(r["reverse"])
    ):
        raise ValueError(f"清仓事件身份不符 {r}")
    return v, arm, p["loss"], p["reverse"]


def unique(rows):
    keys = ("version", "arm", "seed", "owner", "code", "exit_tick")
    result = {tuple(r[k] for k in keys): r for r in rows}
    if len(result) != len(rows):
        raise ValueError("重复清仓事件")
    return result


def check_match(full, matrix):
    original = unique(full)
    subset = unique([e for e in matrix if e["version"] == "base"])
    if original.keys() != subset.keys():
        raise ValueError("主线清仓事件集合不符")
    extra = {"observations", "strong", "upstream", "pending", "paused", "plan"}
    for key, r in original.items():
        if r.keys() != subset[key].keys() or any(
            r[k] != subset[key][k] for k in r if k not in extra
        ):
            raise ValueError(f"主线清仓记录不符 {key}")


def cohort(rows):
    episodes = [
        Episode(
            exit_tick=int(r["exit_tick"]),
            entry_tick=int(r["entry_tick"]),
            order_tick=int(r["order_tick"]),
            sent=int(r["sent"]),
        )
        for r in unique(rows).values()
    ]
    result = summarize(episodes)
    return {
        k: result[k]
        for k in (
            "exits",
            "reentered",
            "previous",
            "sent_after",
            "full_day",
            "next_day",
        )
    }


def flat(events):
    names = [r["code"] for r in events if not int(r["entry_tick"])]
    if len(names) != len(set(names)):
        raise ValueError("同一账户标的有多段未回补")
    return set(names)


def changes(records):
    # 按开局名单选人，保留从未清仓的账户，比较各户期末尚未回补的标的集合。
    grouped = defaultdict(list)
    for r in records:
        if r["style"] == "ActiveTrader":
            grouped[
                r["version"], int(r["arm"]), int(r["seed"]), int(r["owner"])
            ].append(r)
    paired = defaultdict(Counter)
    members = {
        (s, o): {v: expected(s, o, m)["reverse"] for v, m in MODES.items()}
        for s in SEEDS
        for o in OWNERS
        if expected(s, o, 0)["style"] == "ActiveTrader"
    }
    for x, y in (("base", "permute"), ("base", "trend"), ("permute", "trend")):
        for a in (16, 316):
            for (s, o), reverse in members.items():
                old, new = grouped[x, a, s, o], grouped[y, a, s, o]
                prior, later = flat(old), flat(new)
                paired[x, y, a, reverse[x], reverse[y]].update(
                    accounts=1,
                    exits_before=len(old),
                    exits_after=len(new),
                    flat_before=len(prior),
                    flat_after=len(later),
                    both=len(prior & later),
                    left=len(prior - later),
                    added=len(later - prior),
                )
    return [
        dict(before=x, after=y, arm=a, was_reverse=f, now_reverse=g, **counts)
        for (x, y, a, f, g), counts in sorted(paired.items())
    ]


def main(full, matrix, out, pairs):
    with full.open() as f, matrix.open() as m:
        checks, records = list(csv.DictReader(f)), list(csv.DictReader(m))
    check_match(checks, records)
    counts = Counter()
    for v, mode in MODES.items():
        for s in SEEDS:
            for o in OWNERS:
                p = expected(s, o, mode)
                if p["style"] == "ActiveTrader":
                    counts[v, p["loss"], p["reverse"]] += 1
    grouped = defaultdict(list)
    rows = []
    for r in records:
        if r["style"] == "ActiveTrader":
            grouped[classify(r)].append(r)
    for (v, loss, reverse), accounts in sorted(counts.items()):
        for arm in (16, 316):
            events = grouped.pop((v, arm, loss, reverse), [])
            rows.append(
                dict(
                    version=v,
                    arm=arm,
                    loss=loss,
                    reverse=reverse,
                    accounts=accounts,
                    **cohort(events),
                )
            )
    if grouped or not records or not checks:
        raise ValueError("未覆盖全部机构组")
    write(out, rows)
    write(pairs, changes(records))


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
