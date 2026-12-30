"""配对重评前后两种执行节奏，沿用 R24 的缺失值和中位差口径。"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r24.matrix import contrasts, CODES, SEEDS, series, write  # noqa: E402


def compare(groups, field):
    rows = contrasts(
        dict(
            uniform=groups["uniform"],
            pace=groups["pace"],
            impact=groups["decay"],
            sell=groups["both"],
        ),
        field,
    )
    for row in rows:
        row["effect"] = row["effect"].replace("impact", "decay")
    return rows


def matrix(root):
    tables = {m: series(root / m) for m in ("uniform", "pace", "decay", "both")}
    fields = """days two zero zero_pct no_trade silent60 flat60 own cv upper lower abs_p95_bp
        longest_down buy_chase_sync sell_qty sell_chase_qty sell_trend sell_chase_sync
        sell_chase_sync_pct inst_sell active_buy active_sell peak wan_min yuan_bp buy
        eligible next_sold next_pct next_return_bp next_cost next_net unsold_pct""".split()
    totals, pairs, seeds = [], [], []
    for price, arm in (("original", 17), ("200", 317)):
        for code in ("all", *CODES):
            groups = {}
            for name, table in tables.items():
                group = {}
                for s in ("all", *SEEDS):
                    key = arm, str(s), code
                    r = table[key]
                    if name != "uniform" and table[arm - 1, str(s), code] != dict(
                        tables["uniform"][key], arm=str(arm - 1)
                    ):
                        raise ValueError(f"R22 对照不一致 {name} {key}")
                    group[s] = {k: r[k] for k in fields}
                    if s != "all" and code == "all":
                        seeds.append(
                            dict(price=price, version=name, seed=s, **group[s])
                        )
                total = group.pop("all")
                for k in "days two zero no_trade upper lower sell_chase_sync eligible next_sold next_cost next_net".split():
                    if int(total[k]) != sum(int(x[k]) for x in group.values()):
                        raise ValueError(f"汇总不一致 {name} {price} {code} {k}")
                totals.append(dict(price=price, code=code, version=name, **total))
                groups[name] = group
            for field in fields:
                if code != "all" and field not in (
                    "two",
                    "lower",
                    "no_trade",
                    "next_pct",
                    "next_return_bp",
                    "sell_chase_sync",
                ):
                    continue
                pairs.extend(
                    dict(price=price, code=code, **r) for r in compare(groups, field)
                )
    out = root / "matrix"
    out.mkdir()
    for name, rows in (("versions", totals), ("pairs", pairs), ("seeds", seeds)):
        write(out / (name + ".csv"), rows)


if __name__ == "__main__":
    matrix(Path(sys.argv[1]))
