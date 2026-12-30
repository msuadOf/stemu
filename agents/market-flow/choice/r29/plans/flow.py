"""机构方向计划逐拍复核。只读本轮诊断，未观察拍不复用历史评分。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path


STYLES = {"Growth", "Balanced", "Defensive", "DeepValue", "ActiveTrader"}
OWNERS = range(501, 526)
CODES = ("000812", "002156", "300260", "600101", "600610")
PAUSES = {"IntradayDropAcceleration", "AdverseSelection", "RiskPressure"}
OFFERS = {"OppositeQuoteProbe", "SameSidePatience", "UrgentProtectedLimit"}
WAITS = {
    "withdraw",
    "no_grant",
    "InsufficientBudget",
    "NoLegalPriceWithinProtection",
    "IncompleteBook",
    "EmptyBook",
    "PendingReconsideration",
    "PauseRequested",
}
COLUMNS = (
    "not_due",
    "skip",
    "outside",
    "insufficient",
    "valuation",
    "below",
    "sell_signal",
    "buy_not_open",
    "sell_plan",
    "buy_pending",
    *sorted(PAUSES),
    *sorted(WAITS),
    "no_quote",
    "submit_not_seen",
    "submitted",
)
EXTRA = (
    "scored",
    "missing_fund",
    "score_sell",
    "positive_below",
    "score_buy",
    "ready_buy",
    "buy_in_sell_plan",
    "unvalued_buy",
    "buy_plan",
    "no_bid_floor",
    "incomplete_floor",
    "incomplete_other",
)


def reason(direction, status, inflight, score, threshold, ready, quote, submitted):
    if (
        direction not in ("Buy", "Sell", "none")
        or inflight not in (0, 1)
        or threshold < 0
        or ready not in ("unused", "missing", "ready")
        or (direction == "none" and status != "-")
        or (direction != "none" and status not in PAUSES | {"active"})
        or (
            score not in ("outside", "insufficient")
            and (not isinstance(score, int) or not -10000 <= score <= 10000)
        )
        or (quote and quote not in OFFERS | WAITS)
        or (direction != "Buy" and (quote or submitted))
        or (submitted and quote not in OFFERS)
    ):
        raise ValueError("计划诊断字段不一致")
    if direction == "Sell":
        return "sell_plan"
    if direction == "Buy":
        if status in PAUSES:
            return status
        if inflight:
            return "buy_pending"
        if quote in OFFERS:
            return "submitted" if submitted else "submit_not_seen"
        return quote if quote else "no_quote"
    if score in ("outside", "insufficient"):
        return score
    if ready == "missing":
        return "valuation"
    if score >= threshold:
        return "buy_not_open"
    return "sell_signal" if score <= -threshold else "below"


def parse_score(token):
    return token if token in ("outside", "insufficient") else int(token)


def unique(rows, key, value):
    if key in rows:
        raise ValueError(f"重复记录 {key}")
    rows[key] = value


def read(folder):
    attention, profiles, plans, quotes, t0, subs = {}, {}, {}, {}, {}, {}
    with (folder / "2001.log").open() as log:
        for line in log:
            if not line.startswith(("P29,", "U29,", "Q29,", "T29,", "O,")):
                continue
            x = line.rstrip().split(",")
            if x[0] == "O":
                if x[4:7] == ["N", "P", "B"]:
                    key = (int(x[1]) - 1) * 255 + int(x[2]), int(x[3]), int(x[8])
                    if 16 <= (key[0] - 1) % 255 + 1 <= 252:
                        unique(subs, key, int(x[7]))
                continue
            tick = int(x[1])
            if not 16 <= (tick - 1) % 255 + 1 <= 252 or tick > 25 * 255:
                continue
            if x[0] == "U29":
                _, _, o, seen, due = x
                if int(due) <= tick or seen not in ("0", "1") or int(o) not in OWNERS:
                    raise ValueError(line)
                unique(attention, (tick, int(o)), int(seen))
                continue
            key = tick, i, o = tuple(map(int, x[1:4]))
            if o not in OWNERS or not 0 <= i < len(CODES):
                raise ValueError(line)
            if x[0] == "T29":
                unique(t0, key, tuple(map(int, x[11:14])))
            elif x[0] == "P29":
                style, score, ready, threshold, held, direction, status, pending = x[4:]
                if profiles.setdefault(o, style) != style or int(held) < 0:
                    raise ValueError(line)
                unique(
                    plans,
                    key,
                    (
                        direction,
                        status,
                        int(pending),
                        parse_score(score),
                        int(threshold),
                        ready,
                    ),
                )
            else:
                unique(quotes, key, x[4])
    seen_count = sum(attention.values())
    if (
        set(profiles) != set(OWNERS)
        or set(profiles.values()) != STYLES
        or len(plans) != seen_count * len(CODES)
        or plans.keys() != t0.keys()
        or not quotes.keys() <= plans.keys()
        or not subs.keys() <= plans.keys()
        or any(attention.get((t, o)) != 1 for t, i, o in plans)
    ):
        raise ValueError(
            f"观察与计划、报价、做 T 或申报记录不一致 {folder} {seen_count} {len(plans)} {len(t0)}"
        )
    with (folder / "2001.plans").open() as f:
        for row in csv.DictReader(f):
            if profiles[int(row["owner"])] != row["style"]:
                raise ValueError(f"计划归属与风格不符 {row}")
    return profiles, attention, plans, quotes, t0, subs


def score_features(p, book, why):
    direction, _, _, score, threshold, ready = p
    evaluated = isinstance(score, int)
    strong = evaluated and score >= threshold
    bid, ask, lower = book
    floor = not bid and ask == lower and lower > 0
    return Counter(
        {
            why: 1,
            "scored": int(evaluated),
            "missing_fund": int(ready == "missing"),
            "score_sell": int(evaluated and score <= -threshold),
            "positive_below": int(evaluated and 0 < score < threshold),
            "score_buy": int(strong),
            "ready_buy": int(strong and ready != "missing"),
            "buy_in_sell_plan": int(
                strong and ready != "missing" and direction == "Sell"
            ),
            "unvalued_buy": int(strong and ready == "missing"),
            "buy_plan": int(direction == "Buy"),
            "no_bid_floor": int(floor),
            "incomplete_floor": int(why == "IncompleteBook" and floor),
            "incomplete_other": int(why == "IncompleteBook" and not floor),
        }
    )


STAGES = (
    "unseen",
    "no_score_buy",
    "no_ready_buy",
    "ready_no_plan",
    "buy_prequote",
    "quote_gate",
    "book_wait",
    "not_sent",
    "sent",
)


def stage(row):
    """互斥分钟统计。取当拍所有机构中已经到达的最靠后环节，单项命中另报。"""
    if row["submitted"]:
        return "sent"
    if row["submit_not_seen"]:
        return "not_sent"
    if row["IncompleteBook"] or row["EmptyBook"]:
        return "book_wait"
    if (
        row["InsufficientBudget"]
        or row["NoLegalPriceWithinProtection"]
        or row["no_grant"]
    ):
        return "quote_gate"
    if row["buy_plan"]:
        return "buy_prequote"
    if row["ready_buy"]:
        return "ready_no_plan"
    if row["score_buy"]:
        return "no_ready_buy"
    return "unseen" if row["not_due"] + row["skip"] == len(OWNERS) else "no_score_buy"


def scan(job):
    version, folder = job
    profiles, attention, plans, quotes, t0, subs = read(folder)
    gaps = {}
    with (folder / "windows.csv").open() as f:
        for r in csv.DictReader(f):
            t, i = int(r["tick"]), int(r["stock"])
            if (
                not 16 <= (t - 1) % 255 + 1 <= 252
                or not 1 <= t <= 25 * 255
                or not 0 <= i < len(CODES)
                or r["window"] not in ("upstream", "learn", "budget")
            ):
                raise ValueError(r)
            unique(gaps, (t, i), r["window"])
    counts, minutes = defaultdict(Counter), defaultdict(Counter)
    if version == "stress" and Counter(gaps.values()) != Counter(
        upstream=5914, learn=133, budget=285
    ):
        raise ValueError("未命中 R28 约定样本")
    for day in range(25):
        for rel in range(16, 253):
            tick = day * 255 + rel
            for i, code in enumerate(CODES):
                sample = gaps.get((tick, i))
                per_min = Counter()
                for o in OWNERS:
                    key = tick, i, o
                    if key in plans:
                        why = reason(*plans[key], quotes.get(key, ""), key in subs)
                        if sample and key in subs:
                            raise ValueError(f"无新买申报窗口出现买计划申报 {key}")
                        record = score_features(plans[key], t0[key], why)
                    else:
                        if attention.get((tick, o)) == 1:
                            raise ValueError(f"缺少方向计划 {key}")
                        record = (
                            Counter(skip=1)
                            if (tick, o) in attention
                            else Counter(not_due=1)
                        )
                    per_min.update(record)
                    if sample == "upstream":
                        for by, name in (
                            ("style", profiles[o]),
                            ("style_stock", f"{profiles[o]}-{code}"),
                            ("stock", code),
                            ("owner", str(o)),
                        ):
                            counts[sample, by, name].update(record)
                if sum(per_min[k] for k in COLUMNS) != len(OWNERS):
                    raise ValueError("逐拍分支不闭合")
                for scope in ("all", sample) if sample else ("all",):
                    counts[scope, "all", "all"].update(per_min)
                    x = minutes[scope]
                    x["windows"] += 1
                    x[stage(per_min)] += 1
                    for name in COLUMNS + EXTRA:
                        x[name] += int(per_min[name] > 0)
                    x["no_observation"] += int(
                        per_min["skip"] + per_min["not_due"] == len(OWNERS)
                    )
    result = []
    for (scope, by, k), x in sorted(counts.items()):
        result.append(
            dict(
                version=version,
                scope=scope,
                by=by,
                name=k,
                owners=sum(x[c] for c in COLUMNS),
                **{c: x[c] for c in COLUMNS + EXTRA},
            )
        )
    if any(sum(row[s] for s in STAGES) != row["windows"] for row in minutes.values()):
        raise ValueError("分钟分解不闭合")
    return result, [
        dict(
            version=version,
            scope=scope,
            **{
                k: row[k]
                for k in ("windows", *STAGES, *COLUMNS, *EXTRA, "no_observation")
            },
        )
        for scope, row in sorted(minutes.items())
    ]


def write(path, rows):
    with path.open("x", newline="") as f:
        out = csv.DictWriter(f, fieldnames=rows[0].keys(), lineterminator="\n")
        out.writeheader()
        out.writerows(rows)


def run(root, out, versions):
    with ProcessPoolExecutor(len(versions)) as pool:
        data = list(pool.map(scan, [(v, root / v / "trace") for v in versions]))
    out.mkdir()
    for col, file in enumerate(("observations.csv", "minutes.csv")):
        write(out / file, [x for r in data for x in r[col]])


if __name__ == "__main__":
    run(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
