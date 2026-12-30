"""按对照版窗口核对机构双向做 T 与盘口。股票日分组仅限事后研究。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r26.tail.tail import CODES, SEEDS, read_days, write  # noqa: E402

SIDES = {"B": "buy", "S": "sell"}
MEASURES = "days qty two zero no_trade missing_bid bid60 frozen60 touch".split() + [
    side + "_" + name
    for side in SIDES.values()
    for name in ("orders", "qty", "filled", "active", "passive", "auction", "dry")
]


def classify(r):
    prev, hi, lo, close, qty, up, down = (
        int(r[k])
        for k in ("prev", "high", "low", "close", "qty", "upper_qty", "lower_qty")
    )
    if not (
        prev > 0 and 0 < lo <= close <= hi and min(up, down) >= 0 and up + down <= qty
    ):
        raise ValueError(f"非法日线 {r}")
    if not qty or up or down:
        return set()
    delta = (close - prev) * 10000
    kinds = set()
    if 0 < delta <= 300 * prev:
        kinds.add("positive")
        if delta > 50 * prev:
            kinds.add("rise")
    if abs(delta) <= 50 * prev and lo < hi:
        kinds.add("range")
    return kinds


def legs(lines):
    """O 的 B/S 是主动方向。成交的第一个动机始终是买腿，第二个是卖腿。"""
    data = defaultdict(Counter)
    left = Counter()
    for line in lines:
        if not line.startswith("O,"):
            continue
        v = line.strip().split(",")
        if "T" not in v[5:7]:
            continue
        action = v[4]
        day, tick, idx, qty = map(int, (v[1], v[2], v[3], v[7]))
        if not (
            1 <= day <= 25 and 1 <= tick <= 255 and 0 <= idx < len(CODES) and qty > 0
        ):
            raise ValueError(f"日序、股票或股数越界 {line}")
        a = data[CODES[idx], day]
        if action == "N":
            if (
                len(v) != 9
                or v[5] != "T"
                or v[6] not in SIDES
                or not 501 <= int(v[8]) <= 525
            ):
                raise ValueError(f"做 T 委托不符 {line}")
            side = SIDES[v[6]]
            left[day, idx, side, int(v[8]), tick] += qty
            a[side + "_orders"] += 1
            a[side + "_qty"] += qty
            continue
        if len(v) != 15 or action not in ("A", "B", "S") or int(v[8]) == int(v[9]):
            raise ValueError(f"成交异常或本户交易 {line}")
        for j, direction in enumerate(("B", "S")):
            if v[5 + j] != "T":
                continue
            owner, submitted = int(v[8 + j]), int(v[10 + j])
            side = SIDES[direction]
            key = day, idx, side, owner, submitted
            if submitted > tick or left[key] < qty:
                raise ValueError(f"做 T 成交找不到受理余量 {line}")
            left[key] -= qty
            role = (
                "auction"
                if action == "A"
                else "active"
                if action == direction
                else "passive"
            )
            a[side + "_" + role] += qty
            a[side + "_filled"] += qty
    return data


def check(row, x):
    if x["buy_filled"] != row["T_all"]:
        raise ValueError("做 T 买入与真实交割不符")
    for side in SIDES.values():
        filled = x[side + "_filled"]
        if filled != sum(
            x[side + "_" + k] for k in ("active", "passive", "auction")
        ) or filled > min(row["qty"], x[side + "_qty"]):
            raise ValueError(f"{side} 成交量与受理或日线不符")


def select(a, b, scope, kind):
    if not a or a.keys() != b.keys() or scope not in ("same", "common", "previous"):
        raise ValueError("窗口或配对股票日异常")
    keys = []
    for c, d in a:
        if scope == "previous" and d == 1:
            continue
        k = c, d - 1 if scope == "previous" else d
        if kind in a[k] and (scope != "common" or kind in b[k]):
            keys.append((c, d))
    return keys


def summarize(data, keys):
    total = Counter()
    for k in keys:
        total.update(data[k])
    return total


def signs(pairs, field):
    delta = [b[field] - a[field] for a, b in pairs if a["days"]]
    return (
        sum(d < 0 for d in delta),
        delta.count(0),
        sum(d > 0 for d in delta),
        len(pairs) - len(delta),
    )


def anchor(lines, full=False):
    """在候选同一状态下比较两种低吸基数。保留现金上限、整手和原有一手下限。"""
    seen = set()
    initial = {}
    result = defaultdict(Counter)
    for line in lines:
        if line.startswith("J27,"):
            o, i, qty = map(int, line.strip().split(",")[1:])
            if not (
                501 <= o <= 525
                and 0 <= i < len(CODES)
                and qty >= 0
                and (i, o) not in initial
            ):
                raise ValueError(f"开局仓位不合法 {line}")
            initial[i, o] = qty
            continue
        if not line.startswith("Z,") or line.count(",") != 8:
            continue
        _, t, i, o, first, current, pressure, cap, raw = line.strip().split(",")
        t, i, o, first, current, cap, raw = map(
            int, (t, i, o, first, current, cap, raw)
        )
        strength = float(pressure)
        key = t, i, o
        if not (
            key not in seen
            and 1 <= t <= 25 * 255
            and 0 <= i < len(CODES)
            and 501 <= o <= 525
            and (not full or (i, o) in initial)
            and 0 <= first == initial.setdefault((i, o), first)
            and current >= 100
            and 0.15 <= strength <= 1
            and 0 <= cap <= 40000
            and cap % 100 == 0
        ):
            raise ValueError(f"低吸决策异常 {line}")
        seen.add(key)
        ratio = 0.002 + 0.008 * strength
        if raw != int(first * ratio):
            raise ValueError(f"开局持股与原量不符 {line}")

        def allowed(amount):
            return min(max(amount, 100), cap) // 100 * 100

        held = allowed(int(current * ratio))
        opening = allowed(raw)
        result[CODES[i], (t - 1) // 255 + 1].update(
            observations=1,
            up=int(opening > held),
            same=int(opening == held),
            down=int(opening < held),
            held_qty=held,
            opening_qty=opening,
            added=max(opening - held, 0),
            removed=max(held - opening, 0),
        )
    if full and len(initial) != 25 * len(CODES):
        raise ValueError("缺少开局持股")
    return result


def load(job):
    root, arm, seed = job
    stem = root / f"arm-{arm}/{seed}"
    dates, rows, _ = read_days(stem, 25)
    with stem.with_suffix(".log").open() as f:
        orders = legs(f)
    if arm in (17, 317):
        with stem.with_suffix(".log").open() as f:
            decisions = anchor(f, full=True)
        for k, r in decisions.items():
            rows[k].update(r)
    groups = {}
    with stem.with_suffix(".csv").open() as f:
        for r in csv.DictReader(f):
            k = r["code"], dates.index(r["date"]) + 1
            groups[k] = classify(r)
            x = orders[k]
            check(rows[k], x)
            rows[k].update(x)
            for side in SIDES.values():
                rows[k][side + "_dry"] = int(not x[side + "_filled"])
    if groups.keys() != rows.keys() or orders.keys() != rows.keys():
        raise ValueError(f"股票或日期缺失 {stem}")
    return (arm, seed), (dates, groups, rows)


def combine(a, b, scope, kind):
    if a[0] != b[0]:
        raise ValueError("配对日历不符")
    if scope == "liquid":
        keys = [
            (c, d)
            for c, d in select(a[1], b[1], "previous", kind)
            if a[2][c, d - 1]["two"] > 0 and a[2][c, d - 1]["missing_bid"] < 60
        ]
    else:
        keys = list(a[1]) if scope == "all" else select(a[1], b[1], scope, kind)
    return {k: a[2][k] for k in keys}, {k: b[2][k] for k in keys}


def extreme(samples):
    """分别取缺买一增加和减少最多的配对日。"""
    rows = [(s, k, a[k], b[k]) for s, a, b in samples for k in a]

    def diff(r):
        return r[3]["missing_bid"] - r[2]["missing_bid"]

    return [pick(rows, key=diff) for pick in (max, min)] if rows else []


def fields(r):
    return {k: r[k] for k in MEASURES}


def matrix(root, out):
    if out.exists():
        raise ValueError(f"拒绝覆盖 {out}")
    jobs = [(root, a, s) for a in (16, 17, 316, 317) for s in SEEDS]
    print(f"{root.name} 正常日核对，{len(jobs)} 局，24 路", flush=True)
    with ProcessPoolExecutor(24) as pool:
        runs = dict(pool.map(load, jobs))
    group, seed_rows, paired, details = [], [], [], []
    pre, liquid = [], []
    scopes = [("all", "all")] + [
        (i, k)
        for i in ("previous", "same", "common")
        for k in ("rise", "range", "positive")
    ]
    for price, arm in (("original", 16), ("200", 316)):
        # 事后敏感性检查，保持预设分组的输出不变。
        for kind in ("range", "rise", "positive"):
            total = [Counter(), Counter()]
            for seed in SEEDS:
                for i, subset in enumerate(
                    combine(runs[arm, seed], runs[arm + 1, seed], "liquid", kind)
                ):
                    total[i].update(summarize(subset, subset))
            for variant, r in zip(("control", "budget"), total, strict=True):
                liquid.append(
                    dict(price=price, kind=kind, variant=variant, **fields(r))
                )
        for scope, kind in scopes:
            key = dict(price=price, scope=scope, kind=kind)
            samples = []
            pairs = []
            totals = [Counter(), Counter()]
            for seed in SEEDS:
                a, b = combine(runs[arm, seed], runs[arm + 1, seed], scope, kind)
                samples.append((seed, a, b))
                pair = [summarize(x, x) for x in (a, b)]
                pairs.append(pair)
                for i, row in enumerate(pair):
                    if row["days"] != len(a):
                        raise ValueError("样本数不符")
                    totals[i].update(row)
                    seed_rows.append(
                        dict(
                            **key,
                            seed=seed,
                            variant=("control", "budget")[i],
                            **fields(row),
                        )
                    )
            if scope == "previous":
                z = totals[1]
                if (
                    z["observations"] != z["up"] + z["down"] + z["same"]
                    or z["held_qty"] + z["added"] != z["opening_qty"] + z["removed"]
                ):
                    raise ValueError("低吸基数配对未守恒")
                pre.append(
                    dict(
                        **key,
                        **{
                            k: z[k]
                            for k in "days observations down same up held_qty opening_qty added removed".split()
                        },
                    )
                )
            for name, row in zip(("control", "budget"), totals, strict=True):
                group.append(dict(**key, variant=name, **fields(row)))
            for field in MEASURES[1:]:
                less, same, more, missing = signs(pairs, field)
                paired.append(
                    dict(
                        **key,
                        field=field,
                        less=less,
                        same=same,
                        more=more,
                        missing=missing,
                    )
                )
            for label, (s, (c, d), x, y) in zip(("max", "min"), extreme(samples)):
                for name, row in (("control", x), ("budget", y)):
                    details.append(
                        dict(
                            **key,
                            delta_extreme=label,
                            seed=s,
                            code=c,
                            day=d,
                            variant=name,
                            **fields(row),
                        )
                    )
    out.mkdir()
    for filename, rows in (
        ("liquid", liquid),
        ("anchor", pre),
        ("groups", group),
        ("seeds", seed_rows),
        ("pairs", paired),
        ("examples", details),
    ):
        write(out / f"{filename}.csv", rows)
    print(
        f"{root.name} 核对完成，{len(group)} 组，{len(seed_rows)} 个种子分组",
        flush=True,
    )


if __name__ == "__main__":
    matrix(Path(sys.argv[1]), Path(sys.argv[2]))
