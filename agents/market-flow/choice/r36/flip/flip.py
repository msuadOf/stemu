"""R36 用散户本人的有效分项重算所有反手决策。"""

import csv
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from fractions import Fraction
import math
from itertools import product
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(HERE / "r35/zeros"))
from silence import classify, parse, check, SEEDS, stamp, day, span  # noqa: E402

NAMES = ("Fundamental", "Trend", "PriceVolume", "Technical", "ExperienceCost")
VERSIONS = ("score_base", "score_wide", "score_cage", "flip_open", "flip_test")
ORIGINAL = dict(score_base="base", score_wide="wide10", score_cage="cage_wide10")
INDEPENDENT = {"InsufficientHistory", "BaselinePositioning"}


def blend(values, weights, exclude=None):
    num = den = 0
    for i, (v, w) in enumerate(zip(values, weights, strict=True)):
        if v is not None and i != exclude:
            den += w
            num += v * w
    return round(Fraction(num, den)) if den else None


def drivers(values, weights, side):
    q = [v * w if v is not None else 0 for v, w in zip(values, weights, strict=True)]
    lead = max(range(5), key=lambda i: (q[i] * side, i))
    score = blend(values, weights)
    check(score is not None and score * side > 0, values, weights, side, score)
    without = blend(values, weights, lead)
    used = sum(w for v, w in zip(values, weights, strict=True) if v is not None)
    result = dict(
        driver=NAMES[lead],
        score=score,
        used=used,
        without_driver=without,
        supported=int(without is not None and without * side > 0),
    )
    for i, name in enumerate(NAMES):
        result[name] = values[i]
        result[name + "_weight"] = weights[i]
        result[name + "_contribution"] = round(q[i] / used, 4)
        result["without_" + name] = blend(values, weights, i)
    return result


def read_inputs(line):
    tag, *fields = line.rstrip("\n").split(",")
    check(tag == "B36" and len(fields) == 17, line)
    t, owner, code, old, new, supported, changed = map(int, fields[:7])
    values = tuple(int(v) if v else None for v in fields[7:12])
    weights = tuple(map(int, fields[12:]))
    check(
        sum(weights) == 10000
        and min(weights) >= 0
        and all(x is None or abs(x) <= 10000 for x in values),
        line,
    )
    check(old * new < 0 and supported in (0, 1) and changed in (0, 1), line)
    return t, owner, code, old, new, supported, changed, values, weights


def confirm(r, x, enabled):
    t, owner, code, old, new, supported, changed, values, weights = x
    check((r.tick, r.owner, r.code, r.delta) == (t, owner, code, old), r, x)
    out = drivers(values, weights, 1 if new > 0 else -1)
    check(out["score"] == int(r.score) and out["supported"] == supported, r, x)
    check(r.reason in ("PersonalAnalysis", "T1Locked"), r)
    if r.reason == "T1Locked":
        check(new < 0 and not r.eligible and not r.intents, r)
    expect = (
        enabled
        and r.motive in INDEPENDENT
        and r.orig == r.code
        and not supported
        and r.reason == "PersonalAnalysis"
    )
    check(changed == expect and r.want == (old if changed else new), r, x)
    return dict(changed=changed, **out)


def rollup(meta, c):
    r = dict(**meta)
    for field in (
        "buys",
        "sell",
        "same",
        "switch",
        "unlocked",
        "locked",
        "posted",
        "pending",
        "sell_to_buy",
        "changed_buy",
        "changed_sell",
        "supported",
        *NAMES,
    ):
        r[field] = c[field]
    check(
        r["sell"]
        == r["same"] + r["switch"]
        == r["unlocked"] + r["locked"]
        == sum(c[k] for k in NAMES),
        r,
    )
    for k in ("sell", "same", "posted"):
        r[k + "_pct"] = round(100 * r[k] / r["buys"], 5)
    return r


def tape(thirty, five, relative, imbalance):
    # 仅针对零成交日的公开量价。半小时历史不足时不使用量比项，否则零收益令量比项为零。
    check(
        thirty in (None, 0) and relative == 0 and five == -39 and -1 <= imbalance <= 1,
        thirty,
        five,
        relative,
        imbalance,
    )
    depth = math.copysign(math.floor(abs(imbalance * 10000) + 0.5), imbalance)
    if thirty is None:
        return five * 10, int(depth)
    return round(Fraction(five * 10 * 6, 10)), round(Fraction(int(depth), 2))


def episode(rows):
    check([int(row["tick"]) for row in rows] == list(range(16, 253)), len(rows))
    check(len({int(r["prev"]) for r in rows}) == 1, rows[0])
    check(all(int(r["buy"]) + int(r["sell"]) == int(r["qty"]) for r in rows), rows[0])
    return dict(
        prev=int(rows[0]["prev"]),
        zero=sum(int(r["qty"]) == 0 for r in rows),
        both=sum(bool(r["bid"] and r["ask"]) for r in rows),
        two=sum(bool(int(r["buy"]) and int(r["sell"])) for r in rows),
        shares=sum(int(r["qty"]) for r in rows),
    )


def read(job):
    root, v, a, s = job
    logfile = Path(f"arm-{a}") / f"{s}.log"
    details = {}
    counts = Counter()
    reasons = Counter()
    cases = []
    public = defaultdict(set)
    track = a == 316 and s == 2004
    target = v == "score_wide" and track
    follow = Counter()
    control = v in ORIGINAL
    if control:
        baseline = root.parent / "astra-r35" / ORIGINAL[v] / logfile
        with baseline.open() as stream:
            expected = Counter(line for line in stream if line.startswith("R31,"))
    with (root / v / logfile).open() as stream:
        for line in stream:
            if track and line.startswith("O,14,"):
                u = line.split(",")
                if u[3] == "3" and 16 <= int(u[2]) <= 252:
                    if u[4] == "N":
                        follow[u[5] + u[6]] += 1
                    else:
                        follow["matched"] += int(u[7])
                continue
            if target and line.startswith("G29,"):
                _, t, i, _, thirty, five, relative, imbalance = line.strip().split(",")
                if i == "3" and day(int(t)) == 14:
                    public[stamp(int(t))].add(
                        (
                            int(thirty) if thirty else None,
                            int(five) if five else None,
                            float(relative),
                            float(imbalance),
                        )
                    )
                continue
            if line.startswith("B36,"):
                x = read_inputs(line)
                k = x[:2]
                check(k not in details, x)
                details[k] = x
                continue
            if not line.startswith("R31,"):
                continue
            if control:
                check(expected[line] > 0, logfile, line)
                expected[line] -= 1
            _, tt, who, _, _, _, _, delta, _ = line.split(",", 8)
            if not span(int(tt)):
                continue
            key = int(tt), int(who)
            x = details.pop(key, None)
            if int(delta) <= 0 and x is None:
                continue
            r = parse(line)
            facts = confirm(r, x, not control) if x is not None else None
            if r.delta < 0:
                counts["sell_to_buy"] += int(r.want > 0)
                counts["changed_sell"] += facts["changed"]
                continue
            if track and day(r.tick) == 14 and r.orig == 3:
                follow["initial_buy"] += 1
                follow["flip"] += int(r.want < 0 and r.code == 3)
                follow["kept"] += int(r.want > 0 and r.code == 3)
                follow["restored"] += int(facts is not None and facts["changed"])
            counts["buys"] += 1
            if facts:
                counts["changed_buy"] += facts["changed"]
            if r.want >= 0:
                continue
            check(facts is not None and r.action == "Reduce" and r.held > 0, r)
            same = r.orig == r.code
            counts["sell"] += 1
            counts["same" if same else "switch"] += 1
            counts["locked" if r.reason == "T1Locked" else "unlocked"] += 1
            counts["posted"] += int(r.intents > 0)
            counts["pending"] += r.pending
            counts[facts["driver"]] += 1
            counts["supported"] += facts["supported"]
            reasons[
                r.motive,
                r.reason,
                "same" if same else "switch",
                facts["driver"],
                facts["supported"],
            ] += 1
            if target and day(r.tick) == 14 and r.orig == r.code == 3:
                cases.append(
                    dict(
                        tick=stamp(r.tick),
                        owner=r.owner,
                        style=r.style,
                        initial=r.motive,
                        held=r.held,
                        cost=r.cost,
                        add=r.delta,
                        reduce=-r.want,
                        eligible=-r.eligible,
                        stage=classify(r),
                        submitted=r.intents,
                        bid=r.bid,
                        ask=r.ask,
                        limit=r.limit if r.intents else None,
                        **facts,
                    )
                )
    for row in cases:
        obs = public[row["tick"]]
        check(len(obs) == 1, row, obs)
        (inputs,) = obs
        check(tape(*inputs) == (row["Trend"], row["PriceVolume"]), row, inputs)
        row.update(
            zip(
                ("thirty_bp", "five_bp", "relative_volume", "imbalance"),
                inputs,
                strict=True,
            )
        )
    check(not details, logfile, len(details))
    if control:
        check(not any(expected.values()), v, a, s)
    sample = None
    if track:
        with (root / v / logfile.with_suffix(".minute")).open() as f:
            items = [
                r
                for r in csv.DictReader(f)
                if r["code"] == "600101"
                and int(r["day"]) == 14
                and 16 <= int(r["tick"]) <= 252
            ]
        sample = dict(
            version=v,
            **episode(items),
            **{
                k: follow[k]
                for k in "initial_buy flip kept restored RB RS TB TS PB PS HB HS".split()
            },
        )
        check(sample["shares"] == follow["matched"], sample)
        if target:
            check(
                (
                    sample["initial_buy"],
                    sample["flip"],
                    sample["TB"],
                    sample["zero"],
                    sample["both"],
                )
                == (21, 21, 197, 237, 237),
                sample,
            )
    return dict(version=v, arm=a, seed=s), counts, reasons, cases, sample


def write(path, rows):
    with path.open("x") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


def main(root, out):
    jobs = [(root, *u) for u in product(VERSIONS, (16, 316), SEEDS)]
    print("14 路复查散户四十二局基线、二十八局反手实验", flush=True)
    total = defaultdict(Counter)
    detail = defaultdict(Counter)
    seeds = []
    focus = []
    episodes = []
    with ProcessPoolExecutor(14) as pool:
        for m, n, buckets, cases, one in pool.map(read, jobs):
            if one:
                episodes.append(one)
            v, a = m["version"], m["arm"]
            seeds.append(rollup(m, n))
            total[v, a].update(n)
            detail[v, a].update(buckets)
            if v == "score_wide":
                focus += cases
    check(
        len(focus) == 21 and len({(r["tick"], r["owner"]) for r in focus}) == 21, focus
    )
    check(
        Counter(r["initial"] for r in focus)
        == {"InsufficientHistory": 9, "BaselinePositioning": 12},
        focus,
    )
    rows = []
    for (v, a), group in detail.items():
        for (initial, final, kind, driver, supported), n in sorted(group.items()):
            rows.append(
                dict(
                    version=v,
                    arm=a,
                    initial=initial,
                    final=final,
                    kind=kind,
                    driver=driver,
                    supported=supported,
                    count=n,
                )
            )
    out.mkdir()
    write(out / "case.csv", sorted(focus, key=lambda r: (r["tick"], r["owner"])))
    write(out / "seeds.csv", seeds)
    write(out / "episode.csv", episodes)
    write(out / "drivers.csv", rows)
    write(
        out / "totals.csv",
        [rollup(dict(version=v, arm=a), n) for (v, a), n in total.items()],
    )
    print("散户反手分量与对照逐项一致")


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
