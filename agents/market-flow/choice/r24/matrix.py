"""同一价格、种子、股票的 2×2 对照。保留所有主效应和两项决策的交互。"""

import sys
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r23.compare import CODES, SEEDS, series, write  # noqa: E402


def contrasts(values, field):
    base = values["uniform"]
    if not base or any(rows.keys() != base.keys() for rows in values.values()):
        raise ValueError("版本间种子不齐")
    results = []
    for effect, weights in (
        ("impact", {"uniform": -1, "impact": 1}),
        ("pace", {"uniform": -1, "pace": 1}),
        ("both", {"uniform": -1, "sell": 1}),
        ("pace_on_impact", {"impact": -1, "sell": 1}),
        ("impact_on_pace", {"pace": -1, "sell": 1}),
        ("interaction", {"uniform": 1, "impact": -1, "pace": -1, "sell": 1}),
    ):
        diffs = [
            round(sum(float(values[k][s][field]) * n for k, n in weights.items()), 6)
            for s in base
            if all(values[k][s][field] != "" for k in weights)
        ]
        results.append(
            dict(
                effect=effect,
                field=field,
                less=sum(x < 0 for x in diffs),
                same=diffs.count(0),
                more=sum(x > 0 for x in diffs),
                missing=len(base) - len(diffs),
                median=median(diffs) if diffs else None,
            )
        )
    return results


def main(root, previous):
    old = series(previous)
    arms = {m: series(root / m) for m in ("impact", "pace", "sell")}
    totals, paired, samples = [], [], []
    fields = """days two no_trade zero_pct silent60 flat60 own cv upper lower abs_p95_bp
        longest_down buy_qty buy_chase_sync sell_qty sell_chase_qty sell_trend sell_chase_sync
        sell_chase_sync_pct one multi inst_sell active_buy active_sell peak wan_min yuan_bp
        eligible next_sold next_pct next_return_bp unsold_pct""".split()
    for price, b in (("original", 16), ("200", 316)):
        for code in ("all", *CODES):
            groups = {}
            for name, table, arm in [
                ("main", old, b),
                ("uniform", old, b + 1),
                *((name, table, b + 1) for name, table in arms.items()),
            ]:
                group = {}
                for seed in ("all", *SEEDS):
                    r = table[arm, str(seed), code]
                    if name == "uniform":
                        for other in arms.values():
                            if dict(r, arm=str(b)) != other[b, str(seed), code]:
                                raise ValueError(
                                    f"R22 对照不一致 {price} {code} {seed}"
                                )
                    group[seed] = {k: r[k] for k in fields}
                totals.append(
                    dict(price=price, code=code, version=name, **group.pop("all"))
                )
                if code == "all":
                    samples.extend(
                        dict(price=price, seed=s, version=name, **r)
                        for s, r in group.items()
                    )
                groups[name] = group
            for field in fields:
                if code != "all" and field not in (
                    "two",
                    "no_trade",
                    "sell_chase_sync",
                    "sell_qty",
                ):
                    continue
                paired.extend(
                    dict(price=price, code=code, **row)
                    for row in contrasts(groups, field)
                )
    out = root / "matrix"
    out.mkdir()
    write(out / "versions.csv", totals)
    write(out / "pairs.csv", paired)
    write(out / "seeds.csv", samples)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
