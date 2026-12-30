"""共用 R31 逐笔校验，核对基准、四格交互和每千次跳价。"""

import csv
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r31.lab import market as m  # noqa: E402

VERSIONS = ("base", "keep", "guard", "combo", "exit_noval", "ext_book")


def contrast(b, k, g, c):
    return dict(
        keep=k - b,
        guard=g - b,
        combo=c - b,
        guard_after_keep=c - k,
        interaction=c - k - g + b,
    )


def rate(n, d):
    if not 0 <= n <= d:
        raise ValueError(f"异常次数 {n}/{d}")
    return round(1000 * n / d, 3) if d else None


def checked(days, own):
    if days != 875 or own:
        raise ValueError(f"股票日或同户成交异常 {days}, {own}")


def audit(job):
    root, v, a, s = job
    rel = Path(v) / f"arm-{a}" / str(s)
    stem = root / rel
    if v in ("base", "guard"):
        m.check_replay(stem, root.parent / "astra-r31" / rel)
    if a == 16 and v in ("guard", "combo"):
        m.check_replay(
            stem, root / ("base" if v == "guard" else "keep") / f"arm-{a}" / str(s)
        )
    last = {}
    penny = jumps = pairs = 0
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if not line.startswith("O,"):
                continue
            r = line.split(",")
            if r[4] not in ("B", "S"):
                continue
            k = r[1], r[3], int(r[2]) >= 136
            price = int(r[12])
            if k in last:
                pairs += 1
                gap = abs(price - last[k])
                if gap * 100 >= last[k]:
                    jumps += 1
                    penny += int(gap == 1)
            last[k] = price
    return (v, a, s), (pairs, jumps, penny)


def main(root, out):
    m.VERSIONS = VERSIONS
    m.KEYS = (
        m.KEYS + "both one missing_ask silent60 one_windows one_trade15 qty".split()
    )
    m.main(root, out)
    jobs = [(root, v, a, s) for v in VERSIONS for a in (16, 316) for s in m.SEEDS]
    print("14 路复验 R31 回放、原价预算与跳价分差", flush=True)
    with ProcessPoolExecutor(14) as p:
        details = dict(p.map(audit, jobs))
    totals = {}
    effects = []
    rates = []
    with (out / "market.csv").open() as f:
        for r in csv.DictReader(f):
            if r["code"] != "all":
                continue
            v, a, s = r["version"], int(r["arm"]), r["seed"]
            n = {k: int(r[k]) for k in m.KEYS}
            totals[v, a, s] = n
            seeds = m.SEEDS if s == "all" else [int(s)]
            pairs, jumps, penny = map(
                sum, zip(*(details[v, a, x] for x in seeds), strict=True)
            )
            if (pairs, jumps) != (n["pairs"], n["jump100"]):
                raise ValueError(r)
            if s == "all":
                checked(int(r["days"]), n["own"])
                rates.append(
                    dict(
                        version=v,
                        arm=a,
                        pairs=pairs,
                        jump100=jumps,
                        penny_jump=penny,
                        per1000=rate(jumps, pairs),
                        multi_cent_per1000=rate(jumps - penny, pairs),
                        one_tick_per1000=rate(n["one"], n["both"]),
                        next_trade_per1000=rate(n["one_trade15"], n["one_windows"]),
                    )
                )
    for a in (16, 316):
        for s in ("all", *map(str, m.SEEDS)):
            for k in (
                "two",
                "missing_bid",
                "frozen60",
                "no_trade",
                "B_R",
                "S_R",
                "jump100",
            ):
                effects.append(
                    dict(
                        arm=a,
                        seed=s,
                        field=k,
                        **contrast(*(totals[v, a, s][k] for v in VERSIONS[:4])),
                    )
                )
    m.write(out / "rates.csv", rates)
    m.write(out / "interaction.csv", effects)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
