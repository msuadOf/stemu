"""方向计划五项评分的同拍重算。真实交易路径不读取任何复算结果。"""

import csv
import math
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from flow import CODES, parse_score, unique, write

FACTORS = ("fundamental", "trend", "volume", "technical", "experience")


def even(n, d):
    integer, remainder = divmod(abs(n), d)
    return (
        integer + int(2 * remainder > d or (2 * remainder == d and integer % 2 == 1))
    ) * (-1 if n < 0 else 1)


def blend(scores, weights):
    numerator, denominator = 0, 0
    for score, weight in zip(scores, weights, strict=True):
        if not 0 <= weight <= 10000:
            raise ValueError("权重超出范围")
        if score is not None:
            if not -10000 <= score <= 10000:
                raise ValueError("分量超过范围")
            numerator += score * weight
            denominator += weight
    return even(numerator, denominator) if denominator else None


def norm(x, k):
    return None if x is None else max(-10000, min(10000, even(10000 * x, k)))


def trend(short, long):
    return blend([norm(short, 300), norm(long, 1000)], [4, 6])


def bp(x):
    if not math.isfinite(x):
        return None
    v = x * 10000
    base = math.trunc(v)
    return base + int(v - base >= 0.5) - int(v - base <= -0.5)


def volume(short, relative, imbalance):
    raw = bp(relative)
    sign = 0 if short is None else int(short > 0) - int(short < 0)
    s = (
        norm(raw - 10000, 10000) * sign
        if raw is not None and short is not None
        else None
    )
    return blend([s, norm(bp(imbalance), 10000)], [5, 5])


def log_rows(path):
    plans, signals, paths = {}, {}, {}
    with path.open() as f:
        for line in f:
            if not line.startswith(("D29,", "G29,", "P29,")):
                continue
            x = line.strip().split(",")
            if len(x) != {"D29": 20, "G29": 8, "P29": 12}[x[0]]:
                raise ValueError(line)
            key = tuple(map(int, x[1:4]))
            if not 16 <= (key[0] - 1) % 255 + 1 <= 252:
                continue
            if x[0] == "D29":
                if int(x[-1]) <= 0:
                    raise ValueError(line)
                unique(
                    signals,
                    key,
                    (
                        [int(s) if s else None for s in x[4:9]],
                        list(map(int, x[9:14])),
                        list(map(int, x[14:19])),
                    ),
                )
            elif x[0] == "G29":
                unique(
                    paths,
                    key,
                    (
                        int(x[4]) if x[4] else None,
                        int(x[5]) if x[5] else None,
                        float(x[6]),
                        float(x[7]),
                    ),
                )
            elif x[5] != "outside":
                unique(plans, key, (x[4], parse_score(x[5]), x[6], int(x[7])))
    if not plans or plans.keys() != signals.keys() or plans.keys() != paths.keys():
        raise ValueError(
            f"逐拍评分未对齐 {path} {len(plans)} {len(signals)} {len(paths)}"
        )
    return plans, signals, paths


def scan(job):
    version, folder = job
    with (folder / "trace/windows.csv").open() as f:
        selected = {
            (int(x["tick"]), int(x["stock"]))
            for x in csv.DictReader(f)
            if x["window"] == "upstream"
        }
    plans, signals, paths = log_rows(folder / "detail/2001.log")
    with (folder / "trace/2001.log").open() as f:
        before = {}
        for line in f:
            if line.startswith("P29,"):
                x = line.strip().split(",")
                key = tuple(map(int, x[1:4]))
                if 16 <= (key[0] - 1) % 255 + 1 <= 252 and x[5] != "outside":
                    unique(before, key, (x[4], parse_score(x[5]), x[6], int(x[7])))
    if before != plans:
        raise ValueError("第二次评分重放不一致")
    modes = {}
    data = defaultdict(Counter)
    seen = set()
    for (t, i, o), (style, score, ready, threshold) in plans.items():
        values, w, orig = signals[t, i, o]
        short, long, relative, imbalance = paths[t, i, o]
        normal = trend(short, long)
        actual = values[1]
        opposite = trend(short, -long if long is not None else None)
        if actual != normal and (style != "ActiveTrader" or actual != opposite):
            raise ValueError(f"趋势不一致 {t} {i} {o} {actual} {normal} {opposite}")
        if style == "ActiveTrader" and opposite != normal:
            mode = "reverse" if actual == opposite else "trend"
            if modes.setdefault(o, mode) != mode:
                raise ValueError("本人五日解释不一致")
        if volume(short, relative, imbalance) != values[2]:
            raise ValueError(
                f"量价不一致 {t} {i} {o} {values[2]} {short} {relative} {imbalance}"
            )
        if (
            sum(w) != 10000
            or sum(orig) != 10000
            or min(orig) < 0
            or blend(values, w) != (score if score != "insufficient" else None)
        ):
            raise ValueError(f"综合分不一致 {t} {i} {o}")
        if (t, i) not in selected:
            continue
        if score == "insufficient":
            raise ValueError("窗口存在未评分项，请另列缺信息")
        seen.add((t, i))
        used = sum(weight for weight, s in zip(w, values) if s is not None)
        impact = [weight * (v or 0) for weight, v in zip(w, values)]
        worst = (
            FACTORS[min(range(5), key=lambda j: impact[j])]
            if min(impact) < 0
            else "none"
        )
        row = Counter(
            n=1,
            score=score,
            score_buy=int(score >= threshold),
            buy_with_value=int(score >= threshold and ready != "missing"),
            strongest_negative=int(worst != "none"),
            boost=int(w != orig),
            short_falling=int(short is not None and short < 0),
            long_falling=int(long is not None and long < 0),
            short_flat=int(short == 0),
            imbalance_floor=int(imbalance == -1),
            thin_volume=int(relative < 1),
            extreme_value=int(values[0] == -10000 and w[0] > 0),
            positive_cost=int(values[4] is not None and values[4] > 0),
            positive_trend=int(actual is not None and actual > 0),
            reverse_recognized=int(actual != normal),
            reflection_buy=int(
                style == "ActiveTrader"
                and blend([values[0], opposite, *values[2:]], w) >= threshold
            ),
        )
        for j, k in enumerate(FACTORS):
            neutral = values.copy()
            if values[j] is not None:
                neutral[j] = 0
            row[k + "_mean"] = impact[j] / used
            row[k + "_dominates"] = int(k == worst)
            row[k + "_neutral_buy"] = int(blend(neutral, w) >= threshold)
            row[k + "_absent"] = int(values[j] is None)
        for by, name in [
            ("all", "all"),
            ("style", style),
            ("owner", str(o)),
            ("stock", CODES[i]),
        ]:
            data[by, name].update(row)
    out = []
    for (by, name), x in sorted(data.items()):
        result = {
            k: round(x[k] / x["n"], 4) if k.endswith("_mean") or k == "score" else x[k]
            for k in x
        }
        out.append(
            dict(
                version=version,
                by=by,
                name=name,
                mode=modes.get(int(name), "") if by == "owner" else "",
                **result,
            )
        )
    print(
        version,
        "复算综合评分、趋势与量价",
        len(plans),
        "上游分钟有评分",
        len(seen),
        "ActiveTrader 五日方向",
        modes,
        flush=True,
    )
    return out


if __name__ == "__main__":
    root = Path(sys.argv[1])
    with ProcessPoolExecutor(2) as pool:
        tables = list(pool.map(scan, [(v, root / v) for v in ("stress", "base")]))
    write(Path(sys.argv[2]), [r for rows in tables for r in rows])
