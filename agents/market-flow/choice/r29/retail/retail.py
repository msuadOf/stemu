"""按开局可用现金选大散户，逐拍核对调度、实际判断、执行意图和买入申报。"""

import csv
import gzip
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass
from pathlib import Path

CODES = ("000812", "002156", "300260", "600101", "600610")
STYLES = ("Dormant", "LongTerm", "Noise", "DipBuyer", "Momentum", "Panic")
STAGES = (
    "not_due",
    "attention_skip",
    "no_target",
    "other",
    "wait",
    "sell",
    "ineligible",
    "cancel",
    "keep",
    "cross",
    "floor",
    "ceiling",
    "funds",
    "lot",
    "intent_only",
    "submitted",
)
SCORES = ("positive", "flat", "negative", "insufficient", "absent")


def rank(funds, count=500, keep=50):
    owners = sorted(funds, key=lambda o: (-funds[o][0], o))
    if len(owners) != count or any(
        funds[o][1] != n or funds[o][0] < 0 for n, o in enumerate(owners, 1)
    ):
        raise ValueError("开局名册或可用现金排名有误")
    return owners[:keep]


def score(token):
    if token in ("X", "I"):
        return "absent" if token == "X" else "insufficient"
    n = int(token)
    if abs(n) > 10000:
        raise ValueError("评分越界")
    return "positive" if n > 0 else ("negative" if n < 0 else "flat")


@dataclass(frozen=True)
class Decision:
    stock: int
    action: str
    reason: str
    desired: int
    executable: int
    cash: int
    active: int
    cancel: int
    intents: int
    quote: str
    scores: tuple

    @classmethod
    def read(cls, v):
        d = cls(
            int(v[0]), v[1], v[2], *map(int, v[3:9]), v[9], tuple(map(score, v[10:]))
        )
        if not (
            -1 <= d.stock < len(CODES)
            and len(d.scores) == len(CODES)
            and 0 <= d.cancel <= d.active <= 1
            and 0 <= d.intents <= 2
            and (not d.active or not d.intents)
            and d.cash >= 0
            and min(0, d.desired) <= d.executable <= max(0, d.desired)
            and d.quote in ("none", "floor", "cross", "ceiling", "lot", "funds")
        ):
            raise ValueError(f"账户决策异常 {v}")
        return d


def status(t, due, observes, decision):
    if (t >= due) != (observes is not None) or bool(observes) != (decision is not None):
        raise ValueError(f"调度、观察、决策三者不一致 {t} {due} {observes} {decision}")
    if t < due:
        return "not_due"
    return "observed" if observes else "attention_skip"


def classify(d, i, submitted):
    if submitted and (
        i != d.stock or d.executable <= 0 or not 0 < submitted <= d.intents
    ):
        raise ValueError("实际买单无法追溯到该户当拍买入意图")
    if d.stock < 0:
        return "no_target"
    if d.stock != i:
        return "other"
    if d.desired <= 0:
        return "sell" if d.desired < 0 else "wait"
    if not d.executable:
        return "ineligible"
    if d.active:
        return "cancel" if d.cancel else "keep"
    if not d.intents:
        if d.quote == "none":
            raise ValueError(f"买量为正却没有跟踪到报价或资金约束 {d}")
        return d.quote
    return "submitted" if submitted else "intent_only"


def classify_window(bid, qty, new, raw, revised):
    if bid or qty or new:
        return None
    return "upstream" if not raw else ("learn" if not revised else "budget")


def put(items, key, value):
    if key in items:
        raise ValueError(f"记录重复 {key}")
    items[key] = value


def read_log(path):
    funds, styles, schedule, attention, choices = {}, {}, {}, {}, {}
    bids, candidates, learned = Counter(), Counter(), Counter()
    for row in path:
        if not row.startswith(("R29C,", "R29D,", "R29A,", "R29R,", "O,", "Y,")):
            continue
        v = row.rstrip().split(",")
        if v[0] == "O":
            if v[4] == "N" and v[6] == "B":
                t = (int(v[1]) - 1) * 255 + int(v[2])
                bids[t, int(v[3]), int(v[8])] += 1
            continue
        if v[0] == "Y":
            k = int(v[1]), int(v[2])
            candidates[k] += int(v[5])
            learned[k] += int(v[9])
            continue
        if v[0] == "R29C":
            put(funds, int(v[1]), tuple(map(int, v[2:])))
            continue
        k = t, o = tuple(map(int, v[1:3]))
        if v[0] == "R29D":
            if styles.setdefault(o, v[4]) != v[4] or v[4] not in STYLES:
                raise ValueError("户别风格漂移")
            put(schedule, k, int(v[3]))
        elif v[0] == "R29A":
            if v[3] not in ("0", "1"):
                raise ValueError("观察标志非法")
            put(attention, k, v[3] == "1")
        else:
            put(choices, k, Decision.read(v[3:]))
    owners = rank(funds)
    if (
        styles.keys() != set(owners)
        or not choices.keys() <= attention.keys() <= schedule.keys()
    ):
        raise ValueError("覆盖的账户或调度记录不一致")
    for k, due in schedule.items():
        status(k[0], due, attention.get(k), choices.get(k))
    for (t, i, o), count in bids.items():
        if o in styles:
            classify(choices[t, o], i, count)
    return (
        owners,
        funds,
        styles,
        schedule,
        attention,
        choices,
        bids,
        candidates,
        learned,
    )


def windows(root, bids, raw, learned):
    new = {(t, i) for t, i, _ in bids}
    actual, expected = {}, {}
    ticks = set()
    with (root / "2001.minute").open() as f:
        for v in csv.DictReader(f):
            j = int(v["tick"])
            if not 16 <= j <= 252:
                continue
            t = (int(v["day"]) - 1) * 255 + j
            k = t, CODES.index(v["code"])
            if k in ticks:
                raise ValueError("分钟重复")
            ticks.add(k)
            tag = classify_window(v["bid"], int(v["qty"]), k in new, raw[k], learned[k])
            if tag:
                actual[k] = tag
    if len(ticks) != 25 * 237 * 5:
        raise ValueError("应有五股 25 日连续竞价分钟")
    with (root / "windows.csv").open() as f:
        for row in csv.DictReader(f):
            put(expected, (int(row["tick"]), int(row["stock"])), row["window"])
    if actual != expected:
        raise ValueError(
            f"与上游窗口不一致 {Counter(actual.values())} {Counter(expected.values())}"
        )
    return actual, ticks


def write(path, rows):
    if not rows:
        raise ValueError(f"空表 {path}")
    with path.open("x") as f:
        writer = csv.DictWriter(f, list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def bucket(k):
    t, i = k
    return (t - 1) // 255 + 1, i


def matched(sample, ticks):
    left = {k for k in sample if sample[k] == "upstream"}
    right = set(ticks) - sample.keys()
    common = set(map(bucket, left)) & set(map(bucket, right))
    return tuple(
        sorted(k for k in data if bucket(k) in common) for data in (left, right)
    )


def contrast(variant, sample, ticks, owners, choices):
    # 与同股同日没有入选三类静默窗口的分钟对照，两个样本的股票日等权。
    rows = []
    for side, keys in zip(("upstream", "outside"), matched(sample, ticks), strict=True):
        groups = defaultdict(Counter)
        for t, i in keys:
            s = groups[bucket((t, i))]
            s["minutes"] += 1
            for owner in owners:
                d = choices.get((t, owner))
                if d is None:
                    continue
                s["observed"] += 1
                if d.stock == i:
                    s["selected"] += 1
                    if d.desired > 0:
                        s["buy"] += 1
        for (day, i), c in sorted(groups.items()):
            rows.append(
                dict(
                    variant=variant,
                    day=day,
                    code=CODES[i],
                    sample=side,
                    **{k: c[k] for k in ("minutes", "observed", "selected", "buy")},
                )
            )
    return rows


def run(job):
    cache, variant, dest = job
    root = cache / variant / "trace"
    with (root / "2001.log").open() as f:
        owners, funds, styles, sched, attention, choices, bids, raw, learned = read_log(
            f
        )
    sample, ticks = windows(root, bids, raw, learned)
    if variant == "stress" and Counter(sample.values()) != Counter(
        upstream=5914, learn=133, budget=285
    ):
        raise ValueError("压力样本未还原 R28 旧窗口")
    active = {t for t, _ in ticks}
    if sum(t in active for t, o in sched) != len(active) * 50:
        raise ValueError("连续竞价调度不齐")
    summary = defaultdict(Counter)
    detail = Counter()
    minutes = Counter()
    # 一户在同一拍只观察一次。同拍多股缺档对应多个待解释的股票分钟。
    with gzip.open(dest / f"{variant}.csv.gz", "xt", compresslevel=1) as log:
        out = csv.writer(log, lineterminator="\n")
        out.writerow(
            "window tick code owner style due stage selected action reason score cash desired executable active cancel intents quote".split()
        )
        for (t, i), window in sorted(sample.items()):
            stage_counts = Counter()
            for owner in owners:
                k = t, owner
                d = choices.get(k)
                stage = status(t, sched[k], attention.get(k), d)
                code, style = CODES[i], styles[owner]
                if d:
                    stage = classify(d, i, bids[t, i, owner])
                    report = [
                        CODES[d.stock] if d.stock != -1 else "",
                        d.action,
                        d.reason,
                        d.scores[i],
                        d.cash,
                        d.desired,
                        d.executable,
                        d.active,
                        d.cancel,
                        d.intents,
                        d.quote,
                    ]
                    detail[window, stage, d.reason, d.action, d.scores[i]] += 1
                else:
                    report = [""] * 11
                stage_counts[stage] += 1
                out.writerow([window, t, code, owner, style, sched[k], stage, *report])
                for axis, value in (
                    ("all", "all"),
                    ("style", style),
                    ("code", code),
                    ("owner", owner),
                ):
                    a = summary[window, axis, value]
                    a[stage] += 1
                    if d:
                        a[d.scores[i]] += 1
                        a["observed"] += 1
                        a["selected"] += d.stock == i
                        a["positive_other"] += (
                            d.scores[i] == "positive" and d.stock != i
                        )
                        a["desired_buy"] += d.desired > 0 and d.stock == i
            if sum(stage_counts.values()) != 50:
                raise ValueError("缺少散户")
            watched = 50 - stage_counts["not_due"] - stage_counts["attention_skip"]
            selected = watched - stage_counts["other"] - stage_counts["no_target"]
            wanted = selected - stage_counts["wait"] - stage_counts["sell"]
            category = (
                "no_observer"
                if not watched
                else "no_selection"
                if not selected
                else "no_buy"
                if not wanted
                else "blocked"
            )
            minutes[window, category] += 1
    rows = []
    for (win, axis, name), r in sorted(summary.items()):
        n = sum(r[k] for k in STAGES)
        if (
            n != r["not_due"] + r["attention_skip"] + r["observed"]
            or sum(r[k] for k in SCORES) != r["observed"]
        ):
            raise ValueError("观察或评分口径不一致")
        rows.append(
            dict(
                variant=variant,
                window=win,
                axis=axis,
                value=name,
                cash=funds[name][0] if axis == "owner" else "",
                style=styles[name] if axis == "owner" else "",
                count=n,
                **{
                    k: r[k]
                    for k in (
                        *STAGES,
                        "observed",
                        "selected",
                        "desired_buy",
                        *SCORES,
                        "positive_other",
                    )
                },
            )
        )
    reasons = [
        dict(variant=variant, window=w, stage=s, reason=r, action=a, score=c, count=n)
        for (w, s, r, a, c), n in sorted(detail.items())
    ]
    times = [
        dict(variant=variant, window=w, stage=s, count=n)
        for (w, s), n in sorted(minutes.items())
    ]
    return rows, reasons, times, contrast(variant, sample, ticks, owners, choices)


if __name__ == "__main__":
    root, dest = map(Path, sys.argv[1:3])
    versions = sys.argv[3:]
    if len(set(versions)) != len(versions) or len(versions) < 2:
        raise ValueError("至少需要两条独立轨迹")
    dest.mkdir()
    print("各版本独立进程并行复核", versions, flush=True)
    with ProcessPoolExecutor(len(versions)) as pool:
        outputs = list(pool.map(run, [(root, v, dest) for v in versions]))
    for name, tables in zip(
        ("summary", "reasons", "minutes", "contrast"),
        zip(*outputs, strict=True),
        strict=True,
    ):
        write(dest / f"{name}.csv", [r for table in tables for r in table])
