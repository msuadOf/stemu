"""在固定成交路径上衡量开局技术分的偏移。绝不把替代路径写回市场。"""

import csv
import sys
import subprocess
from concurrent.futures import ProcessPoolExecutor
from fractions import Fraction
from itertools import product
from pathlib import Path

CHOICE = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(CHOICE / "r36/flip"))
from window import check, technical  # noqa: E402
from retail import CODES  # noqa: E402

ARMS = (16, 316)
EXPANDED = range(1000000, 1008192)
GROUPS = ("base", "cage_wide10", "wait_budget", "intent_hold", "tech_div", "combo")


def align(prices, anchor):
    return [round(Fraction(p * anchor, prices[-1])) for p in prices]


def read_openings(rows, seeds):
    openings = {}
    for arm, seed, code, *prices in rows:
        key = (int(arm), int(seed), code)
        check(key not in openings, key)
        values = list(map(int, prices))
        check(len(values) == 60 and min(values) > 0, key)
        openings[key] = values
    check(
        openings.keys() == set(product(ARMS, seeds, CODES)),
        len(openings),
        "开局缺组或多组",
    )
    return openings


def snapshots(anchor, days):
    done = []
    for prev, close, qty in days:
        check(
            prev == anchor and close > 0 and qty >= 0 and (qty or close == prev),
            prev,
            close,
            qty,
            anchor,
        )
        yield done.copy()
        if qty:
            done.append(close)
        anchor = close


def older_history(other, actual):
    """按最近 20 根的首个收盘锚定更早 40 根，保留 SMA20 与 RSI14。"""
    return align(other[:41], actual[40])[:-1] + actual[40:]


def live_scores(lines):
    scores = {}
    for line in lines:
        fields = line.split(",")
        i = int(fields[2])
        check(fields[:2] == ["D29", "3316"] and 0 <= i < len(CODES), line)
        code = CODES[i]
        check(code not in scores, line)
        scores[code] = int(fields[7])
    check(len(scores) == len(CODES), scores)
    return scores


def read_scores(path):
    lines = subprocess.check_output(
        ["rg", "--no-config", "-m5", "^D29,3316,", str(path)], text=True
    )
    return live_scores(lines.splitlines())


def evaluate(prices, substitutes, done):
    """窗口只含截至前一日的有量日 K，同股同价替代前史须共用第一天的前收。"""
    check(len(prices) == 60 and min(prices) > 0 and substitutes, prices)
    anchor = prices[-1]
    actual = technical((prices + done)[-60:])
    score = actual["technical"]
    flat = technical(([anchor] * 60 + done)[-60:])["technical"]
    others = []
    older_opposite = 0
    seen = (prices + done)[-60:]
    for variant in substitutes:
        check(
            len(variant) == 60 and variant[-1] == anchor and min(variant) > 0, variant
        )
        alt = (variant + done)[-60:]
        others.append(technical(alt)["technical"])
        if len(done) <= 19:
            older_opposite += int(
                technical(older_history(alt, seen))["technical"] * score < 0
            )
        else:
            older_opposite += int(others[-1] * score < 0)
    return dict(
        synthetic=max(0, 60 - len(done)),
        sma_score=actual["sma_score"],
        technical=score,
        flat=flat,
        alt_n=len(others),
        alt_mean=round(sum(others) / len(others), 2),
        opposite=sum(v * score < 0 for v in others),
        older_opposite=older_opposite,
        alt_positive=sum(v > 0 for v in others),
        alt_negative=sum(v < 0 for v in others),
    )


def opening_summary(job):
    cohort, code, mature, pairs = job
    signals = [
        tuple(technical((p + [p[-1]] * mature)[-60:]) for p in pair) for pair in pairs
    ]
    row = dict(cohort=cohort, code=code, flat_days=mature, n=len(pairs))
    for key in ("sma_score", "technical"):
        row[f"{key}_opposite"] = sum(a[key] * b[key] < 0 for a, b in signals)
        for i, arm in enumerate(ARMS):
            vals = [v[i][key] for v in signals]
            row[f"{key}_{arm}_positive"] = sum(v > 0 for v in vals)
            row[f"{key}_{arm}_negative"] = sum(v < 0 for v in vals)
            row[f"{key}_{arm}_mean"] = round(sum(vals) / len(vals), 2)
    return row


def collect(path, seed, code, anchor):
    with path.open() as f:
        rows = [row for row in csv.DictReader(f) if row["code"] == code]
    dates = [row["date"] for row in rows]
    check(
        len(rows) == 25
        and dates == sorted(set(dates))
        and all(int(row["seed"]) == seed for row in rows),
        path,
        code,
    )
    return list(
        snapshots(
            anchor,
            [tuple(int(row[k]) for k in ("prev", "close", "qty")) for row in rows],
        )
    )


def cases(job):
    group, arm, seed, code, prices, reference, substitutes, done = job
    r = evaluate(prices, substitutes, done)
    aligned = align(reference, prices[-1])
    cross_arm = technical((aligned + done)[-60:])["technical"]
    return dict(group=group, arm=arm, seed=seed, code=code, **r, cross_arm=cross_arm)


def write(path, rows):
    with path.open("w") as f:
        out = csv.DictWriter(f, fieldnames=rows[0], lineterminator="\n")
        out.writeheader()
        out.writerows(rows)


def run(root, raw, out):
    seeds = list(map(int, (root / "log/seeds").read_text().split()))
    check(len(set(seeds)) == len(seeds) == 7 and set(seeds).isdisjoint(EXPANDED), seeds)
    with raw.open() as f:
        data = read_openings(csv.reader(f), [*seeds, *EXPANDED])
    out.mkdir(exist_ok=True)
    jobs = []
    for cohort, ids in (("held_out", seeds), ("expanded", EXPANDED)):
        for code, days in product(CODES, (0, 13)):
            pairs = [tuple(data[a, s, code] for a in ARMS) for s in ids]
            jobs.append((cohort, code, days, pairs))
    with ProcessPoolExecutor(12) as pool:
        write(out / "openings.csv", list(pool.map(opening_summary, jobs)))
        jobs = []
        logs = {
            (g, a, s): root / g / f"arm-{a}/{s}.log"
            for g, a, s in product(GROUPS, ARMS, seeds)
        }
        observed = dict(zip(logs, pool.map(read_scores, logs.values()), strict=True))
        for g, a, s, c in product(GROUPS, ARMS, seeds, CODES):
            prices = data[a, s, c]
            done = collect(root / g / f"arm-{a}/{s}.csv", s, c, prices[-1])[13]
            check(
                technical((prices + done)[-60:])["technical"] == observed[g, a, s][c],
                g,
                a,
                s,
                c,
                observed[g, a, s][c],
            )
            jobs.append(
                (
                    g,
                    a,
                    s,
                    c,
                    prices,
                    data[sum(ARMS) - a, s, c],
                    [data[a, k, c] for k in EXPANDED[:256]],
                    done,
                )
            )
        write(out / "day14.csv", list(pool.map(cases, jobs)))
    with (CHOICE / "r36/flip/history.csv").open() as f:
        old = [int(r["close"]) for r in csv.DictReader(f) if int(r["qty"]) > 0][-60:]
    past = collect(Path(__file__).with_name("r36.csv"), 2004, "600101", old[-1])[13]
    old_case = evaluate(old, [data[316, k, "600101"] for k in EXPANDED], past)
    check(old_case["technical"] == -3380 and old_case["synthetic"] == 47, old_case)
    write(out / "prior.csv", [old_case])


if __name__ == "__main__":
    run(*map(Path, sys.argv[1:]))
