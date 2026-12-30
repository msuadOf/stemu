"""从初始收盘和实际逐拍成交重建技术窗口，按决策前的可见样本校验。"""

import csv
from collections import Counter
from fractions import Fraction
from pathlib import Path
import sys

from flip import check, day, stamp, span, read_inputs, write


def window(prior, active):
    check(active is None or active > 0, active)
    return (prior + ([] if active is None else [active]))[-60:]


def technical(prices):
    check(len(prices) == 60 and min(prices) > 0, prices)
    short, long = (round(Fraction(sum(prices[-k:]), k)) for k in (20, 60))
    spread = round(Fraction((short - long) * 10000, long))
    sma_score = max(-10000, min(10000, spread * 20))
    deltas = [b - a for a, b in zip(prices[-15:-1], prices[-14:], strict=True)]
    gain = sum(max(0, d) for d in deltas)
    loss = sum(max(0, -d) for d in deltas)
    rsi = round(Fraction(100 * gain, gain + loss)) if gain + loss else 50
    rsi_score = max(-10000, min(10000, (50 - rsi) * 500))
    return dict(
        sma20=short,
        sma60=long,
        sma_bp=spread,
        sma_score=sma_score,
        gain=gain,
        loss=loss,
        rsi=rsi,
        rsi_score=rsi_score,
        technical=round(Fraction(7 * sma_score + 3 * rsi_score, 10)),
    )


def main(root, history, out):
    stem = root / "score_wide/arm-316/2004"
    with history.open() as f:
        prior = [int(x["close"]) for x in csv.DictReader(f) if int(x["qty"]) > 0]
    check(len(prior) == 360, history)
    scores = {}
    active = None
    t = 0
    with stem.with_suffix(".minute").open() as f:
        for row in csv.DictReader(f):
            if row["code"] != "600101":
                continue
            t += 1
            check((day(t), stamp(t)) == (int(row["day"]), int(row["tick"])), row)
            if stamp(t) == 1:
                check(prior[-1] == int(row["prev"]), row)
            if span(t):
                scores[t] = dict(
                    day=day(t),
                    tick=stamp(t),
                    active=active,
                    **technical(window(prior, active)),
                )
            if int(row["qty"]):
                active = int(row["last"])
            if stamp(t) == 255:
                if active is not None:
                    prior.append(active)
                active = None
    check(t == 25 * 255, t)
    counts = Counter()
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if line.startswith("B36,"):
                t, _, i, _, _, _, _, values, _ = read_inputs(line)
                v = values[3]
            elif line.startswith("D29,"):
                u = line.split(",")
                t, i = int(u[1]), int(u[2])
                if not span(t):
                    continue
                v = int(u[7])
            else:
                continue
            if i != 3:
                continue
            check(v == scores[t]["technical"], scores[t], line)
            counts[t, line[:3]] += 1
    records = []
    for t, r in scores.items():
        if r["day"] == 14:
            check(r["technical"] == -3380 and r["active"] is None, r)
        if (
            t - 1 not in scores
            or r["active"] != scores[t - 1]["active"]
            or (r["day"] == 14 and counts[t, "B36"])
        ):
            records.append(dict(**r, B36=counts[t, "B36"], D29=counts[t, "D29"]))
    check(sum(counts[t, "B36"] for t in scores if day(t) == 14) >= 21, len(records))
    write(out, records)
    print({k: sum(counts[t, k] for t in scores) for k in ("B36", "D29")})


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
