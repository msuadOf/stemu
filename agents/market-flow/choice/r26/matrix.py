"""独立核对学习组与 R25 原始对照，按价格、股票与种子配对。"""

import sys
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r23.compare import CODES, SEEDS, paired, series, write  # noqa: E402


def check_base(prev, current, arm):
    if prev["arm"] != str(arm + 1) or dict(prev, arm=str(arm)) != current:
        raise ValueError(f"R25 对照漂移 {prev} {current}")


def compare(a, b, field):
    counts = paired(a, b, field)
    diffs = [
        float(b[k][field]) - float(a[k][field])
        for k in a
        if a[k][field] and b[k][field]
    ]
    return (*counts, median(diffs) if diffs else "")


def matrix(root, old):
    prev, rows = series(old), series(root / "learn")
    fields = """days two zero zero_pct no_trade silent60 flat60 own cv upper lower abs_p95_bp
        longest_down buy_chase_sync sell_qty sell_chase_qty sell_trend sell_chase_sync
        sell_chase_sync_pct inst_sell active_buy active_sell peak wan_min yuan_bp buy
        eligible next_sold next_pct next_return_bp next_cost next_net unsold_pct""".split()
    totals, pairs, seeds = [], [], []
    for price, arm in (("original", 16), ("200", 316)):
        for code in ("all", *CODES):
            for s in ("all", *SEEDS):
                check_base(prev[arm + 1, str(s), code], rows[arm, str(s), code], arm)
            groups = []
            for a, version in [(arm, "both"), (arm + 1, "learn")]:
                group = {s: rows[a, str(s), code] for s in SEEDS}
                total = rows[a, "all", code]
                for k in "days two zero no_trade upper lower sell_chase_sync eligible next_sold next_cost next_net".split():
                    if int(total[k]) != sum(int(x[k]) for x in group.values()):
                        raise ValueError(f"总计不相符 {a} {code} {k}")
                label = dict(price=price, code=code, version=version)
                totals.append(dict(**label, **{k: total[k] for k in fields}))
                if code == "all":
                    for s, r in group.items():
                        seeds.append(dict(**label, seed=s, **{k: r[k] for k in fields}))
                groups.append(group)
            for field in fields:
                lower, same, higher, missing, delta = compare(*groups, field)
                pairs.append(
                    dict(
                        price=price,
                        code=code,
                        field=field,
                        lower=lower,
                        same=same,
                        higher=higher,
                        missing=missing,
                        median_delta=delta,
                    )
                )
    out = root / "matrix"
    out.mkdir()
    for name, data in (("versions", totals), ("pairs", pairs), ("seeds", seeds)):
        write(out / (name + ".csv"), data)


if __name__ == "__main__":
    matrix(Path(sys.argv[1]), Path(sys.argv[2]))
