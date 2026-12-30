"""按本人委托追溯做 T 意愿、受理、成交以及未回款时使用的真实买入成本。"""

import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from math import isqrt
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r20.metrics.metrics import CODES, SEEDS, write  # noqa: E402
from r25.clock_audit import verify  # noqa: E402


def size(qty, ratio, intent, rounding):
    if not (
        0 < qty <= 40000
        and qty % 100 == 0
        and 0 <= ratio <= 10000
        and 0 <= intent < 10000
        and 0 <= rounding < 10000
    ):
        raise ValueError("非法手数或学习比例")
    p = isqrt(ratio * 10000)
    if intent >= p:
        return 0
    lots, rem = divmod(qty // 100 * p, 10000)
    return 100 * (lots + int(rounding < rem))


def pressure(day, costs):
    recent = [(day - d, v) for d, v in costs.items() if 1 <= day - d <= 5]
    norm = sum(2 * v for _, v in recent)
    wait = sum(age * v for age, v in recent)
    return 10000 * norm // (norm + wait) if norm else 10000


def trace(lines, days):
    offers, accepted = {}, {}
    fills = Counter()
    sells = defaultdict(list)
    costs = defaultdict(dict)
    for line in lines:
        if line.startswith("Y,"):
            _, t, i, o, kind, q, r, a, b, n = line.strip().split(",")
            t, i, o, q, r, a, b, n = map(int, (t, i, o, q, r, a, b, n))
            k = t, i, o
            if (
                not 0 < t <= days * 255
                or not 0 <= i < 5
                or not 501 <= o <= 525
                or k in offers
                or kind not in ("dip", "narrow")
                or size(q, r, a, b) != n
            ):
                raise ValueError(f"重复或计算错误 {line}")
            offers[k] = kind, q, r, n
        elif line.startswith("L,"):
            day, o, i, side, q, gross, fees = map(int, line.strip().split(",")[1:])
            if side == 0:
                if day in costs[i, o] or q <= 0 or gross <= 0 or fees < 0:
                    raise ValueError(f"买方交割有误 {line}")
                costs[i, o][day] = gross + fees
        elif line.startswith("O,"):
            v = line.strip().split(",")
            day, tick, i, qty = map(int, (v[1], v[2], v[3], v[7]))
            t = (day - 1) * 255 + tick
            if v[4] == "N":
                if v[5:7] == ["T", "B"]:
                    k = t, i, int(v[8])
                    if k in accepted:
                        raise ValueError(f"同拍多个做 T 买单 {line}")
                    accepted[k] = qty
                continue
            if v[5] == "T":
                fills[(day - 1) * 255 + int(v[10]), i, int(v[8])] += qty
            if v[6] in ("P", "T"):
                sells[i, int(v[9])].append(t)
    if (
        not offers
        or not accepted.keys() <= offers.keys()
        or not fills.keys() <= accepted.keys()
    ):
        raise ValueError("委托缺少意愿或成交缺少委托")
    grouped = defaultdict(Counter)
    for k, (kind, q, r, n) in offers.items():
        t, i, o = k
        day = (t - 1) // 255 + 1
        if accepted.get(k, 0) > n or fills[k] > accepted.get(k, 0):
            raise ValueError(f"受理或成交超过拟申报量 {k}")
        # 期间一个卖出成交都没有时，可由交割含费支出精确复算。卖出当拍不提前使用。
        no_sale = not any((day - 6) * 255 < s < t for s in sells[i, o])
        if no_sale and r != pressure(day, costs[i, o]):
            raise ValueError(f"无卖出时回款比例异常 {k} {r} {costs[i, o]}")
        grouped[day, i, o, kind].update(
            decisions=1,
            discounted=int(r < 10000),
            verified_no_sale=int(no_sale),
            no_sale_discount=int(no_sale and r < 10000),
            wait=int(n == 0),
            smaller=int(0 < n < q),
            original=q,
            proposed=n,
            accepted=accepted.get(k, 0),
            filled=fills[k],
            sum_ratio=r,
        )
    return grouped


def scan(job):
    stem, arm, seed, days = job
    with stem.with_suffix(".log").open() as f:
        return arm, seed, trace(f, days)


def audit(root):
    for a, b, n in (
        ("replay/low", "learn/arm-16/2001", 25),
        ("replay/2001", "long/both/2001", 40),
        ("learn/2001", "learn/arm-317/2001", 25),
    ):
        verify(root / "long" / a, root / b, n)
    jobs = [(root / f"learn/arm-{a}/{s}", a, s, 25) for a in (17, 317) for s in SEEDS]
    jobs.append((root / "long/learn/2001", 0, 2001, 40))
    total = defaultdict(Counter)
    detail = []
    with ProcessPoolExecutor(24) as pool:
        for arm, seed, rows in pool.map(scan, jobs):
            for (day, i, owner, kind), r in sorted(rows.items()):
                if arm == 0:
                    if i == 0 and owner == 512:
                        detail.append(dict(day=day, owner=owner, branch=kind, **r))
                    continue
                for code in ("all", CODES[i]):
                    for label in ("all", kind):
                        total[arm, code, label].update(r)
    out = root / "response"
    out.mkdir()
    write(
        out / "orders.csv",
        [dict(arm=a, code=c, branch=b, **r) for (a, c, b), r in sorted(total.items())],
    )
    write(out / "focus.csv", detail)


if __name__ == "__main__":
    audit(Path(sys.argv[1]))
