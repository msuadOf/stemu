"""两对基线各自核对历史矩阵、活跃度、连续缺买一与新增库存。"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r23.compare import SEEDS, CODES, series, read, write  # noqa: E402
from r26.matrix import check_base, compare  # noqa: E402

METRICS = "days two zero no_trade cv upper lower longest_down sell_chase_sync sell_chase_sync_pct wan_min eligible next_sold next_pct next_return_bp".split()
TAIL = "events T_all missing_bid bid60 frozen60 starts15 rebid15 stalled15 max_next max_pct total_bp".split()


def join_tail(a, b):
    for (
        key
    ) in "days eligible next_sold two no_trade lower next_pct next_return_bp".split():
        column = {
            "lower": "touch",
            "next_pct": "sold_pct",
            "next_return_bp": "sold_bp",
        }.get(key, key)
        if a[key] != b[column]:
            raise ValueError(f"交割与逐笔不符 {key} {a[key]} {b[column]}")
    if (
        not int(b["next_sold"]) <= int(b["max_next"]) <= int(b["eligible"])
        or int(b["events"]) * 25 != int(b["days"]) * 24
    ):
        raise ValueError("退出量越界或日历不符")
    return dict(
        b,
        max_pct=round(100 * int(b["max_next"]) / int(b["eligible"]), 6)
        if int(b["eligible"])
        else "",
    )


def delta(a, b, field):
    return compare(dict(enumerate(a)), dict(enumerate(b)), field)


def matrix(root, version, old):
    data = series(root)
    before = series(old)
    path = root / "tail"
    summary = [x for x in read(path / "groups.csv") if x["scope"] == "all"]
    seeds = read(path / "seeds.csv")
    if len(summary) != 24 or len(seeds) != 108:
        raise ValueError("缺少汇总或种子")
    lookup = {
        (x["price"], x["code"], x["version"], x.get("seed", "all")): x
        for x in summary + seeds
    }
    output, by_seed, pairs = [], [], []
    for p, arm in [("original", 16), ("200", 316)]:
        groups = []
        for side, label in enumerate(("both", "learn")):
            group = []
            for code in ("all", *CODES):
                for s in ("all", *map(str, SEEDS)):
                    row = data[arm + side, s, code]
                    if side == 0:
                        check_base(before[arm + 1, s, code], row, arm)
                    if s != "all" and code != "all":
                        continue
                    tail = join_tail(row, lookup.pop((p, code, label, s)))
                    r = dict(
                        group=version,
                        price=p,
                        code=code,
                        anchor=("current", "opening")[side],
                        **{k: row[k] for k in METRICS},
                        **{k: tail[k] for k in TAIL},
                    )
                    if s == "all":
                        output.append(r)
                    else:
                        by_seed.append(dict(seed=s, **r))
                        group.append(r)
            groups.append(group)
        for field in METRICS + TAIL:
            less, same, more, missing, median = delta(*groups, field)
            pairs.append(
                dict(
                    group=version,
                    price=p,
                    field=field,
                    less=less,
                    same=same,
                    more=more,
                    missing=missing,
                    median=median,
                )
            )
    if lookup:
        raise ValueError("存在未核对的行")
    for key, rows in (("versions", output), ("paired", pairs), ("seeds", by_seed)):
        write(root / (key + ".csv"), rows)


if __name__ == "__main__":
    matrix(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]))
