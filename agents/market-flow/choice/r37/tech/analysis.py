"""同拍同股技术分歧及连续竞价初选买入复核，按独立局并行。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "r36/flip"))
from flip import NAMES, blend, check, confirm, day, drivers, parse, read_inputs, span  # noqa: E402

STYLES = {"Momentum", "Panic", "Noise", "DipBuyer", "LongTerm", "Dormant"}
VERSIONS = (
    "base",
    "cage_wide10",
    "wait_budget",
    "intent_hold",
    "tech_div",
    "combo",
    "style",
    "style_combo",
)
ACTIVE = {"tech_div", "combo", "tech_only", "wide_tech", "style", "style_combo"}


class Panels:
    def __init__(self):
        self.profiles = {}
        self.panels = defaultdict(dict)

    def add(self, line):
        tag, tick, owner, code, style, trend, tech, score = line.strip().split(",")
        t, a, i, x, y, v = map(int, (tick, owner, code, trend, tech, score))
        check(
            tag == "T37" and style in STYLES and 0 <= x < 10000 and 0 < y <= 10000 - x,
            line,
        )
        check(
            0 <= t <= 6375
            and t % 60 == 0
            and 0 <= i < 5
            and 1 <= a <= 500
            and abs(v) <= 10000,
            line,
        )
        check(self.profiles.setdefault(a, (style, x, y)) == (style, x, y), line)
        panel = self.panels[t, i]
        check(a not in panel, line)
        panel[a] = v

    def count(self):
        out = Counter()
        for panel in self.panels.values():
            if len(panel) < 2:
                continue
            scores = set(panel.values())
            out["eligible"] += 1
            out["sampled"] += len(panel)
            out["distinct"] += len(scores)
            out["diverse"] += int(len(scores) > 1)
            out["split"] += int(min(scores) < 0 < max(scores))
            by_style = defaultdict(list)
            for owner, value in panel.items():
                style, x, y = self.profiles[owner]
                by_style[style].append((value, x > y))
            for accounts in by_style.values():
                if len(accounts) >= 2:
                    values, lenses = zip(*accounts, strict=True)
                    out["within_eligible"] += 1
                    out["within_mixed"] += int(len(set(lenses)) > 1)
                    out["within_split"] += int(min(values) < 0 < max(values))
        return out


def replay():
    rows = []
    with (HERE.parents[1] / "r36/flip/results/case.csv").open() as f:
        for r in csv.DictReader(f):
            values = [int(r[k]) if r[k] else None for k in NAMES]
            weights = [int(r[k + "_weight"]) for k in NAMES]
            check(values[3] == -3380 and blend(values, weights) == int(r["score"]), r)
            x, y = weights[1], weights[3]
            values[3] = round(Fraction(-2900 * x - 4500 * y, x + y))
            score = blend(values, weights)
            lead = drivers(values, weights, -1)["driver"] if score < 0 else ""
            style_values = values[:]
            style_values[3] = round(
                Fraction(-2900 * x + (4500 if x > y else -4500) * y, x + y)
            )
            style_score = blend(style_values, weights)
            style_lead = (
                drivers(style_values, weights, -1)["driver"] if style_score < 0 else ""
            )
            rows.append(
                dict(
                    tick=r["tick"],
                    owner=r["owner"],
                    style=r["style"],
                    trend_weight=x,
                    tech_weight=y,
                    old_technical=-3380,
                    new_technical=values[3],
                    style_technical=style_values[3],
                    style_score=style_score,
                    style_negative_driver=style_lead,
                    old_score=int(r["score"]),
                    new_score=score,
                    old_driver=r["driver"],
                    new_negative_driver=lead,
                )
            )
    return rows


def collect(task):
    root, arm, price, seed = task
    meta = dict(arm=arm, price=price, seed=seed)
    panels, details = Panels(), {}
    stats = Counter()
    days = defaultdict(Counter)
    folder = root / arm / f"arm-{price}"
    with (folder / f"{seed}.csv").open() as bars:
        candles = list(csv.DictReader(bars))
        check(
            len(candles) == 125
            and len({(b["date"], b["code"]) for b in candles}) == 125
            and all(int(b["seed"]) == seed for b in candles),
            meta,
        )
    with (folder / f"{seed}.log").open() as stream:
        for line in stream:
            if line.startswith("T37,"):
                panels.add(line)
            elif line.startswith("B36,"):
                row = read_inputs(line)
                check(row[:2] not in details, row)
                details[row[:2]] = row
            elif line.startswith("R31,"):
                _, t, owner, _, orig, _, _, delta, _ = line.split(",", 8)
                if not span(int(t)):
                    continue
                key = int(t), int(owner)
                detail = details.pop(key, None)
                if int(delta) <= 0:
                    continue
                group = days[day(int(t)), int(orig)]
                group["buys"] += 1
                stats["buys"] += 1
                if detail is None:
                    check(int(line.split(",", 12)[11]) >= 0, line)
                    continue
                r = parse(line)
                facts = confirm(r, detail, False)
                if r.orig != r.code:
                    continue
                group["same_flip"] += 1
                stats["same_flip"] += 1
                if facts["driver"] == "Technical":
                    stats["tech_lead"] += 1
                    group["tech_lead"] += 1
                    stats["decisive"] += 1 - facts["supported"]
                    stats["intent"] += int(r.intents > 0)
    check(not details and stats["same_flip"] > 0, meta, len(details))
    stats.update(panels.count())
    check(
        stats["eligible"] > 0 and (stats["diverse"] > 0) == (arm in ACTIVE), meta, stats
    )
    stats["busy_days"] = sum(x["buys"] >= 10 for x in days.values())
    stats["full_reversal"] = sum(
        x["buys"] == x["same_flip"] >= 10 for x in days.values()
    )
    case = days[14, 3]
    for k in ("buys", "same_flip", "tech_lead"):
        stats["day14_" + k] = case[k]
    return meta, stats


FIELDS = "eligible sampled distinct diverse split within_eligible within_mixed within_split buys same_flip tech_lead decisive intent busy_days full_reversal day14_buys day14_same_flip day14_tech_lead".split()


def summary(meta, stats):
    row = dict(**meta, **{k: stats[k] for k in FIELDS})
    for metric, total in (
        ("diverse", "eligible"),
        ("split", "eligible"),
        ("within_split", "within_eligible"),
        ("same_flip", "buys"),
        ("tech_lead", "buys"),
    ):
        row[metric + "_pct"] = round(stats[metric] * 100 / stats[total], 4)
    return row


def write(path, rows):
    with path.open("w") as out:
        table = csv.DictWriter(out, list(rows[0]), lineterminator="\n")
        table.writeheader()
        table.writerows(rows)


def main(root, output):
    seeds = tuple(map(int, (root / "log/seeds").read_text().split()))
    check(
        len(set(seeds)) == len(seeds) == 7
        and set(seeds).isdisjoint({7, 13, 89, 503, 2001, 2004, 2018}),
        seeds,
    )
    tasks = [(root, arm, p, s) for arm in VERSIONS for p in (16, 316) for s in seeds]
    old = [
        (root / "old", arm, 316, s)
        for arm in (
            "wide10",
            "wide_tech",
            "cage_wide10",
            "tech_only",
            "wait_budget",
            "tech_div",
            "combo",
        )
        for s in (2001, 2004)
    ]
    with ProcessPoolExecutor(max_workers=14) as pool:
        held = list(pool.map(collect, tasks))
        previous = list(pool.map(collect, old))
    (baseline,) = [c for m, c in previous if m["arm"] == "wide10" and m["seed"] == 2004]
    check(
        [baseline["day14_" + k] for k in ("buys", "same_flip", "tech_lead")]
        == [21, 21, 14],
        baseline,
    )
    groups = defaultdict(Counter)
    for meta, stats in held:
        groups[meta["arm"], meta["price"]].update(stats)
    output.mkdir(exist_ok=True)
    write(output / "cases.csv", replay())
    write(output / "seeds.csv", [summary(m, s) for m, s in held])
    write(output / "old.csv", [summary(m, s) for m, s in previous])
    write(
        output / "totals.csv",
        [summary(dict(arm=a, price=p), s) for (a, p), s in groups.items()],
    )


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
