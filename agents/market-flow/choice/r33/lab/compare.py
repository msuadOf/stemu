"""共用 R31 逐笔校验，核对基准、父组差异和每千次跳价。"""

import csv
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r31.lab import market as m  # noqa: E402

PARENTS = {
    "keep": "base",
    "keep_review": "keep",
    "exit_noval": "base",
    "trim_step": "exit_noval",
    "stale_plan": "exit_noval",
    "exit_fixed": "exit_noval",
    "ext_book": "base",
    "ext_exit": "ext_book",
    "withdraw_only": "base",
    "withdraw_stress": "exit_noval",
    "risk_only": "base",
    "risk_stress": "withdraw_stress",
}
VERSIONS = ("base", *PARENTS)


def trace(lines):
    # 各自核对事件顺序。不同来源日志的写入交错不构成市场先后关系。
    x, f = [], []
    for line in lines:
        if line.startswith("X32,"):
            x.append(line)
        elif line.startswith("F31,"):
            f.append(line)
    return x, f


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
    if v in ("withdraw_only", "risk_only"):
        prior = root / "base" / f"arm-{a}" / str(s)
        m.check_replay(stem, prior)
        with (
            stem.with_suffix(".log").open() as new,
            prior.with_suffix(".log").open() as old,
        ):
            if trace(new) != trace(old):
                raise ValueError(f"常规入口委托回放发生变化 {rel}")
    if v in ("base", "keep", "exit_noval", "ext_book"):
        ref = root.parent / "astra-r32" / rel
        m.check_replay(stem, ref)
        with (
            stem.with_suffix(".log").open() as new,
            ref.with_suffix(".log").open() as old,
        ):
            x, fills = trace(new)
            if not fills or (x, fills) != trace(old):
                raise ValueError(f"外部承接或委托流水不一致 {rel}")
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
    print("14 路复验 R32 回放、私有余量投影与跳价分差", flush=True)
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
        for v, parent in PARENTS.items():
            for k in m.KEYS:

                def series(name):
                    return {s: totals[name, a, str(s)][k] for s in m.SEEDS}

                effects.append(
                    dict(
                        arm=a,
                        version=v,
                        parent=parent,
                        field=k,
                        **m.comparison(series(parent), series(v)),
                    )
                )
    m.write(out / "rates.csv", rates)
    m.write(out / "effects.csv", effects)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
