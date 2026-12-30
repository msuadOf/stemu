"""把 I37 记忆与 O 真实成交及 R31 个人复评对齐。全部复评与首次复评分开。"""

import csv
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path

FIELDS = "logged same eligible held stress score other".split()


def check(ok, *context):
    if not ok:
        raise ValueError(context)


def audit(lines):
    # O 的主买由 a=B 判定，主动撤单、被动买入和集合成交都不能刷新买入时间。
    history = {}
    decisions = {}
    records = []
    for line in lines:
        if line.startswith("O,"):
            x = line.split(",")
            if x[4] not in ("B", "S", "A"):
                continue
            t = (int(x[1]) - 1) * 255 + int(x[2])
            code = int(x[3])
            if x[4:6] == ["B", "R"]:
                check(x[2] == x[10], line)
                history.setdefault((int(x[8]), code), []).append((t, int(x[12])))
            if x[6] == "R":
                history.setdefault((int(x[9]), code), []).append((t, None))
        elif line.startswith("R31,") and ",PositionRisk," in line:
            x = line.split(",")
            if x[10] != "PositionRisk":
                continue
            key = int(x[1]), int(x[2]), int(x[8])
            check(key not in decisions, line)
            decisions[key] = (
                x[5],
                x[9],
                int(x[11]),
                int(x[12]),
                int(x[21]),
                int(x[27]) if x[27] else None,
            )
        elif line.startswith("I37,"):
            records.append(tuple(map(int, line.split(",")[1:])))
    count = Counter(logged=len(records))
    seen = set()
    for t, who, code, old, reason, new, price, last, stress, hold in records:
        key = t, who, code
        check(key not in seen and key in decisions and new == 1, key)
        seen.add(key)
        prev = next(
            (e for e in reversed(history.get((who, code), [])) if e[0] < t), None
        )
        check(prev == (old, price), key, prev, old, price)
        initial, final, want, execute, orders, score = decisions[key]
        check(initial == "Reduce" and final == ("Hold" if hold else "Reduce"), key)
        if hold:
            check(want == execute == orders == 0 and reason == new, key)
        else:
            check(want < 0 and execute < 0, key)
        if reason != new:
            continue
        count["same"] += 1
        buy = decisions.get((old, who, code))
        check(buy and buy[1] == "Add" and buy[3] > 0 and buy[4] > 0, key, buy)
        if not (1 <= t - old <= 15 and (t - 1) // 255 == (old - 1) // 255):
            check(not hold, key)
            continue
        count["eligible"] += 1
        if stress:
            check(not hold, key)
            count["stress"] += 1
        elif score is not None and score < 0 and (buy[5] is None or score < buy[5]):
            check(not hold, key)
            count["score"] += 1
        elif hold:
            count["held"] += 1
        else:
            count["other"] += 1
    # 反向检查每一次已落在短窗内的同因减仓都能查到记忆日志，避免只验有记录的样本。
    for (t, who, code), d in decisions.items():
        if d[0] != "Reduce" or not (16 <= (t - 1) % 255 + 1 <= 252):
            continue
        prev = next(
            (e for e in reversed(history.get((who, code), [])) if e[0] < t), None
        )
        if prev is None or prev[1] is None:
            continue
        old = prev[0]
        if (
            1 <= t - old <= 15
            and (t - 1) // 255 == (old - 1) // 255
            and (old, who, code) in decisions
        ):
            check((t, who, code) in seen, "缺少 I37", t, who, code, old)
    return count


def read(job):
    root, variant, arm, seed = job
    path = root / variant / f"arm-{arm}" / f"{seed}.log"
    with path.with_suffix(".csv").open() as days:
        check(sum(1 for _ in days) == 126, path, "股票日不完整")
    with path.open() as f:
        result = audit(f)
    check(result["logged"] > 0, path)
    return [variant, arm, seed, *(result[k] for k in FIELDS)]


if __name__ == "__main__":
    root = Path(sys.argv[1])
    seeds = list(map(int, (root / "log/seeds").read_text().split()))
    check(len(set(seeds)) == len(seeds) == 7, seeds)
    jobs = list(product([root], ["intent_hold", "combo"], [16, 316], seeds))
    print(len(jobs), "局，14 路复核买入记忆", flush=True)
    with ProcessPoolExecutor(max_workers=14) as pool:
        rows = list(pool.map(read, jobs))
    with Path(sys.argv[2]).open("x") as out:
        csv.writer(out, lineterminator="\n").writerows(
            [["variant", "arm", "seed", *FIELDS], *rows]
        )
