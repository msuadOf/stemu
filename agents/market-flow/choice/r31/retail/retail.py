"""R31 散户逐次决策与实名委托复核。数据只取本轮模拟。"""

from collections import namedtuple, defaultdict, Counter
import csv
import json
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import sys

SEEDS = (7, 13, 89, 503, 2001, 2004, 2018)
CODES = ("000812", "002156", "300260", "600101", "600610")
PATIENT = ("PersonalAnalysis", "TakeProfit", "BreakEvenRelief", "Pullback")
Row = namedtuple(
    "Row",
    "tick owner style orig initial motive delta code action reason want eligible bid ask trades held cost pending sell cancel intents take anchor budget quote limit score chase",
)


def check(ok, *why):
    if not ok:
        raise ValueError(why)


def parse(line):
    tag, *x = line.strip().split(",")
    check(tag == "R31" and len(x) == len(Row._fields), line)
    r = Row(
        *(
            v
            if k in {"style", "initial", "motive", "action", "reason", "score"}
            else float(v)
            if k == "chase"
            else int(v)
            for k, v in zip(Row._fields, x, strict=True)
        )
    )
    check(
        0 <= r.code < 5
        and 0 <= r.orig < 5
        and 0 < r.tick <= 6375
        and 1 <= r.owner <= 500
        and 0 <= r.chase <= 1,
        r,
    )
    check(not (r.bid and r.ask and r.ask <= r.bid), r)
    check(r.eligible * r.want >= 0 and abs(r.eligible) <= abs(r.want), r)
    check(not r.cancel or r.pending, r)
    check(not r.intents or (not r.pending and r.eligible), r)
    return r


def day(t):
    return 1 + (t - 1) // 255


def stamp(t):
    return 1 + (t - 1) % 255


def cross(r, p):
    return bool(p > 0 and (0 < r.ask <= p if r.want > 0 else r.bid >= p))


def guard(r, version):
    if not r.want:
        return "idle"
    patient = r.reason in PATIENT
    expected = 1
    if version == "guard" and patient:
        expected = max(
            1, r.anchor * (10000 + 4 * int(r.chase * 10000 + 0.5)) // 100000000
        )
    check(r.budget == expected and r.anchor > 0, r)
    if not r.take:
        check(not cross(r, r.limit), r)
        return "wait"
    if not (r.ask if r.want > 0 else r.bid):
        return "empty"
    if not cross(r, r.quote):
        return "restricted"
    if patient:
        expected_price = (
            min(r.quote, r.anchor + r.budget)
            if r.want > 0
            else max(r.quote, r.anchor - r.budget)
        )
        has_cost = r.want < 0 and r.reason in ("TakeProfit", "BreakEvenRelief")
        boundary = max(expected_price, r.cost) if has_cost else expected_price
        check(not r.limit or r.limit == boundary, r)
        if has_cost and r.cost > r.bid:
            return "cost"
        if not cross(r, expected_price):
            return "reference"
    check(cross(r, r.limit), r)
    return "cross"


def classify(r, version="base"):
    stage = guard(r, version)
    if r.pending:
        return "cancel" if r.cancel else "keep"
    return stage


def jump(a, b, filled):
    check(a.owner == b.owner and a.tick < b.tick, a, b)
    out = Counter()
    if day(a.tick) != day(b.tick) or (stamp(a.tick) <= 135) != (stamp(b.tick) <= 135):
        return out
    out["pair"] = 1
    out["changed"] = int(a.code != b.code)
    out["original_changed"] = int(a.orig != b.orig)
    if b.tick - a.tick <= 15 and a.code == b.code and a.want and b.want and not filled:
        out["repeat"] = 1
        out["flip"] = int(a.want * b.want < 0)
    return out


class Episode:
    def __init__(self, row):
        self.r = row
        self.left = {}
        self.active = self.passive = self.auction = self.sent = self.rest = 0
        self.active_orders = set()
        self.small = set()

    def submit(self, key, qty, side):
        check(
            key not in self.left
            and qty > 0
            and side == ("Buy" if self.r.want > 0 else "Sell"),
            self.r,
            key,
        )
        self.left[key] = qty
        self.sent += qty
        if qty <= 500:
            self.small.add(key)

    def fill(self, key, tick, qty, side):
        check(
            day(tick) == day(self.r.tick)
            and self.r.tick <= tick
            and 0 < qty <= self.left[key],
            key,
            tick,
            qty,
        )
        if side is None:
            self.auction += qty
        elif side == ("Buy" if self.r.want > 0 else "Sell"):
            check(self.r.tick == tick, key, tick, self.r)
            self.active += qty
            self.active_orders.add(key)
        else:
            check(side in ("Buy", "Sell"), side)
            self.passive += qty
        self.left[key] -= qty

    def terminate(self, key, qty):
        check(qty == self.left[key] > 0, key, qty)
        self.rest += qty
        self.left[key] = 0

    def complete(self):
        return (
            len(self.left) == self.r.intents
            and not any(self.left.values())
            and self.active + self.passive + self.auction + self.rest == self.sent
        )


def read(stem):
    rows = {}
    tickets = {}
    fills = defaultdict(set)
    with stem.with_suffix(".log").open() as fp:
        for line in fp:
            if line.startswith("R31,"):
                row = parse(line)
                key = row.tick, row.owner
                check(key not in rows, key)
                rows[key] = Episode(row)
            elif line.startswith("F31,"):
                _, d, t, raw = line.split(",", 3)
                tick = 255 * (int(d) - 1) + int(t)
                ((kind, data),) = json.loads(raw).items()
                code = data["code"]
                qty = int(data["qty"])
                if kind == "Execution":
                    for side, leg in (("Buy", "taker"), ("Sell", "maker")):
                        key = code, data[leg]
                        if key in tickets:
                            e = tickets[key]
                            check((e.r.want > 0) == (side == "Buy"), line)
                            e.fill(data[leg], tick, qty, data["side"])
                            fills[e.r.owner, code].add(tick)
                elif kind == "Terminated":
                    key = code, data["order"]
                    if key in tickets:
                        e = tickets[key]
                        check(e.r.owner == int(data["account"]), line)
                        e.terminate(key[1], qty)
                else:
                    check(kind == "Submitted", line)
                    if "Retail" not in data["motive"]:
                        continue
                    e = rows[tick, int(data["account"])]
                    r = e.r
                    check(
                        r.code == code
                        and data["motive"]["Retail"]
                        == dict(style=r.style, reason=r.reason, action=r.action),
                        r,
                        data,
                    )
                    key = code, data["order"]
                    check(key not in tickets, key)
                    tickets[key] = e
                    e.submit(key[1], qty, data["side"])
    check(rows and tickets, stem)
    for e in rows.values():
        check(e.complete(), e.r, e.left)
    return rows, fills


def calm_days(stem):
    with stem.with_suffix(".csv").open() as f:
        days = list(csv.DictReader(f))
    dates = sorted({r["date"] for r in days})
    check(len(dates) == 25 and len(days) == 125, stem)
    calm = set()
    for x in days:
        p = int(x["prev"])
        if (
            int(x["qty"]) == 0
            or max(abs(int(x["close"]) - p), int(x["high"]) - int(x["low"])) * 100 <= p
        ):
            calm.add((dates.index(x["date"]) + 1, CODES.index(x["code"])))
    return calm


def counts(e, version):
    r = e.r
    raw = guard(r, version)
    stage = "cancel" if r.pending and r.cancel else "keep" if r.pending else raw
    values = Counter(
        observed=1,
        want=int(bool(r.want)),
        positive=int(r.want > 0),
        negative=int(r.want < 0),
        initial_want=int(bool(r.delta)),
        converted=int(r.reason == "PersonalAnalysis"),
        override=int(r.orig != r.code),
        overturn=int(r.orig == r.code and r.want * r.delta < 0),
        stopped=int(bool(r.delta) and not r.want),
        patient=int(r.reason in PATIENT and bool(r.want)),
        patient_draw=int(r.reason in PATIENT and bool(r.take)),
        drawn=int(r.take),
        potential=int(raw == "cross"),
        pending_draw=int(r.take and r.pending),
        pending_keep=int(r.pending and not r.cancel),
        cancel=int(bool(r.cancel)),
        reversed_cancel=int(r.cancel and (r.want < 0) != bool(r.sell)),
        repriced_cancel=int(r.cancel and (r.want < 0) == bool(r.sell)),
        cross_no_order=int(stage == "cross" and not r.intents),
        cross_rest=int(stage == "cross" and r.intents and not e.active),
        cross_active=int(stage == "cross" and e.active > 0),
        submitted=len(e.left),
        submitted_qty=e.sent,
        active=len(e.active_orders),
        buy_active=len(e.active_orders) if r.want > 0 else 0,
        sell_active=len(e.active_orders) if r.want < 0 else 0,
        small_active=len(e.active_orders & e.small),
        active_qty=e.active,
        passive_qty=e.passive,
        auction_qty=e.auction,
    )
    if not r.pending:
        values[raw] += 1
    if stage == "reference":
        values["refused"] = 1
        budget = max(
            1, r.anchor * (10000 + 4 * int(r.chase * 10000 + 0.5)) // 100000000
        )
        values["ref_ok"] = int(
            cross(r, r.anchor + budget if r.want > 0 else r.anchor - budget)
        )
    return values


def changing(episodes, fills):
    prev = {}
    motives = {}
    waiting = {}
    stats = defaultdict(Counter)
    for e in episodes:
        r = e.r
        key = r.tick, r.owner
        person = r.owner, r.code
        v = stats[key]

        def filled(a):
            return any(a.tick <= t < r.tick for t in fills[person])

        if r.owner in prev:
            a = prev[r.owner]
            v.update(jump(a, r, filled(a)))
        prev[r.owner] = r
        if r.want:
            if person in motives:
                a = motives[person]
                pair = jump(a, r, filled(a))
                v.update(intent_pair=pair["repeat"], intent_flip=pair["flip"])
            motives[person] = r
        if person in waiting:
            old = waiting.pop(person)
            out = stats[old.tick, old.owner]
            if day(r.tick) == day(old.tick):
                out["revisit"] += 1
                if not r.want:
                    out["revisit_idle"] += 1
                elif r.want * old.want < 0:
                    out["revisit_flip"] += 1
                else:
                    out["revisit_still"] += 1
                    out["revisit_order"] += int(bool(r.intents))
                    out["revisit_active"] += int(bool(e.active))
        if r.cancel and (r.want < 0) == bool(r.sell):
            waiting[person] = r
    return stats


def comparison(rows):
    # 固定每个账户在同一半天对各股的实际观察次数，只对观察次序均匀打乱。
    groups = defaultdict(list)
    for r in rows:
        groups[r.owner, day(r.tick), stamp(r.tick) <= 135].append(r.code)
    out = Counter()
    for stocks in groups.values():
        n = len(stocks)
        out.update(
            pairs=n - 1,
            switches=sum(a != b for a, b in zip(stocks, stocks[1:])),
            expected=(n * n - sum(v * v for v in Counter(stocks).values())) / n,
        )
    return out


def signal(r):
    values = Counter()
    if not r.delta:
        return values
    if r.orig != r.code:
        values["other_stock"] += 1
    elif not r.want:
        values["no_target"] += 1
    elif r.delta * r.want < 0:
        check(
            r.reason in ("PersonalAnalysis", "T1Locked")
            and r.score
            and int(r.score) * r.want > 0,
            r,
        )
        values["from_sell" if r.delta < 0 else "from_buy"] += 1
        values["tiny_flip"] += int(abs(int(r.score)) <= 100)
        values["flipped_order"] += int(bool(r.intents))
    else:
        values["same_side"] += 1
    return values


def first_tick(e):
    r = e.r
    if stamp(r.tick) != 1:
        return Counter()
    out = signal(r)
    out.update(
        observed=1,
        initial_want=int(bool(r.delta)),
        want=int(bool(r.want)),
        overturn=int(r.orig == r.code and r.delta * r.want < 0),
        converted=int(r.reason == "PersonalAnalysis"),
        submitted=len(e.left),
        auction_qty=e.auction,
        passive_qty=e.passive,
    )
    return out


def run(job):
    root, version, arm, seed = job
    stem = root / version / f"arm-{arm}" / str(seed)
    calm = calm_days(stem)
    rows, fills = read(stem)
    continuous = [e for e in rows.values() if 16 <= stamp(e.r.tick) <= 252]
    changes = changing(continuous, fills)
    tables = defaultdict(Counter)
    profiles = {}
    traces = {}
    for e in rows.values():
        early = first_tick(e)
        if early:
            tables["first", "all"].update(early)
            tables["first", e.r.style].update(early)
    for e in continuous:
        r = e.r
        check(profiles.setdefault(r.owner, r.style) == r.style, r)
        out = counts(e, version)
        out.update(changes[r.tick, r.owner])
        out.update(signal(r))
        out["action_" + r.action] += 1
        ids = [
            ("all", "all"),
            ("style", r.style),
            ("original", r.motive),
            ("final", r.reason),
        ]
        if r.style == "DipBuyer" and r.motive in ("Pullback", "RangeBreakdown"):
            ids.append(("focus", "dip"))
        if (
            r.style == "Momentum"
            and r.initial in ("Add", "TryBuy")
            and r.motive in ("Momentum", "RangeBreakout")
        ):
            ids.append(("focus", "chase"))
        if r.style == "Noise" and r.motive == "BaselinePositioning":
            ids.append(("focus", "noise"))
        if r.reason == "BaselinePositioning":
            ids.append(("focus", "kept_noise"))
        if r.style == "Noise" and r.motive == "BaselinePositioning" and r.delta:
            ids.append(("focus", "directional_noise"))
        if r.motive == "BaselinePositioning" and r.delta:
            ids.append(("focus", "directional_baseline"))
        if r.motive == "BaselinePositioning" and r.motive == r.reason:
            ids.append(("focus", "baseline_survived"))
        if r.motive == "BaselinePositioning" and r.delta * r.want < 0:
            ids.append(("focus", "baseline_flipped"))
        if r.reason == "PositionRisk":
            ids.append(("risk", r.style))
        if r.bid > 0 and r.ask - r.bid == 1:
            ids.append(("focus", "penny"))
            if (day(r.tick), r.code) in calm:
                ids.append(("focus", "flat"))
                if r.style == "Noise":
                    ids.append(("focus", "flat_noise"))
                    if r.motive == "BaselinePositioning":
                        ids.append(("focus", "flat_noise_baseline"))
                if r.reason == "BaselinePositioning":
                    ids.append(("focus", "flat_baseline"))
                if r.reason in PATIENT:
                    ids.append(("focus", "flat_patient"))
        for k in ids:
            tables[k].update(out)
        for field in (
            "ref_ok",
            "flip",
            "override",
            "revisit_active",
            "revisit_idle",
            "overturn",
        ):
            if out[field] and field not in traces:
                traces[field] = dict(
                    event=field, day=day(r.tick), t=stamp(r.tick), **r._asdict()
                )
    totals = tables["all", "all"]
    check(
        totals["observed"] == len(continuous)
        and totals["want"] + totals["pending_keep"] + totals["idle"] >= len(continuous),
        stem,
    )
    cmp = comparison(e.r for e in continuous)
    check(
        cmp["pairs"] == totals["pair"] and cmp["switches"] == totals["changed"],
        cmp,
        stem,
    )
    totals["shuffle_expected"] = round(cmp["expected"], 6)
    check(
        totals["initial_want"]
        == sum(
            totals[k]
            for k in ["other_stock", "no_target", "from_sell", "from_buy", "same_side"]
        ),
        stem,
    )
    check(
        totals["cross"]
        == totals["cross_rest"] + totals["cross_no_order"] + totals["cross_active"],
        stem,
    )
    check(
        totals["drawn"]
        == sum(
            totals[k]
            for k in [
                "pending_draw",
                "empty",
                "restricted",
                "reference",
                "cost",
                "cross",
            ]
        ),
        stem,
    )
    for style, n in Counter(profiles.values()).items():
        tables["style", style]["accounts"] = n
    totals.update(
        accounts=len(profiles),
        calm_days=len(calm),
        all_decisions=len(rows),
        total_orders=sum(len(e.left) for e in rows.values()),
    )
    print(version, arm, seed, len(rows), totals["total_orders"], flush=True)
    return version, arm, seed, tables, traces


def write(out, name, rows):
    columns = list(dict.fromkeys(k for row in rows for k in row))
    with (out / name).open("x") as f:
        w = csv.DictWriter(f, fieldnames=columns, lineterminator="\n", restval=0)
        w.writeheader()
        w.writerows(rows)


def main(root, out):
    print("14 路逐人对齐诊断、委托、成交与撤销", flush=True)
    jobs = [
        (root, v, a, s) for v in ("base", "guard") for a in (16, 316) for s in SEEDS
    ]
    grouped = defaultdict(Counter)
    seeds = []
    traces = []
    with ProcessPoolExecutor(14) as pool:
        for version, arm, seed, tables, examples in pool.map(run, jobs):
            for (grain, label), stats in tables.items():
                grouped[version, arm, grain, label].update(stats)
            seeds.append(
                dict(version=version, arm=arm, seed=seed, **tables["all", "all"])
            )
            traces.extend(
                dict(version=version, arm=arm, seed=seed, **r)
                for r in examples.values()
                if seed == 503 and version == "base"
            )
    out.mkdir()
    write(
        out,
        "retail.csv",
        [
            dict(version=v, arm=a, group=g, name=n, **c)
            for (v, a, g, n), c in sorted(grouped.items())
        ],
    )
    write(out, "seeds.csv", seeds)
    write(out, "examples.csv", traces)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
