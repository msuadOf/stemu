"""R28 独立复核四版联合改善、尾部护栏和高价 2001 逐股承接路径。"""

import argparse
import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import combinations, product
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r26.tail.tail import CODES, SEEDS, MEASURES, read_days, write, totals  # noqa: E402

PRICES = ("original", "200")
VERSIONS = ("current", "opening", "a", "b")
SCOPES = dict(all=SEEDS, outlier=(2001,), others=tuple(s for s in SEEDS if s != 2001))
GUARDS = ("touch", "bid60", "frozen60", "no_trade")
KEEP = (
    *MEASURES,
    "events",
    "eligible",
    "next_sold",
    "max_next",
    "next_cost",
    "next_net",
    "open_cost",
    "mark",
    "sold_pct",
    "sold_bp",
    "open_bp",
    "total_bp",
)
MOTIVES = ("T", "P", "R", "H")
FLOW = [
    f"{m}_{f}"
    for m in MOTIVES
    for f in ("accepted", "filled", "active", "auction", "lower_buy", "lower_sell")
]
GAPS = ("old_fill", "no_buy_no_trade", "new_no_trade", "new_fill")


def score(before, after):
    if min(before["eligible"], after["eligible"]) <= 0:
        raise ValueError("无次日可观察的机构买入")
    dt = after["two"] - before["two"]
    dr = (
        after["next_sold"] * before["eligible"]
        - before["next_sold"] * after["eligible"]
    )
    dg = before["missing_bid"] - after["missing_bid"]
    strict = min(dt, dr, dg) > 0
    tail = all(after[k] <= before[k] for k in GUARDS)
    return dict(
        two_up=int(dt > 0),
        rate_up=int(dr > 0),
        gap_down=int(dg > 0),
        more_sold=int(after["next_sold"] > before["next_sold"]),
        two_rate=int(min(dt, dr) > 0),
        joint=int(strict),
        weak=int(min(dt, dr, dg) >= 0 and max(dt, dr, dg) > 0),
        guarded=int(strict and tail),
    )


def index(rows, fields, expected):
    found = {}
    for row in rows:
        key = tuple(row[k] for k in fields)
        if key in found or key not in expected:
            raise ValueError(f"重复或意外分组 {key}")
        found[key] = row
    if expected != found.keys():
        raise ValueError(f"缺分组 {expected - found.keys()}")
    return found


def attach(runs, name, rows):
    if name in runs and runs[name] != rows:
        raise ValueError(f"相邻实验基线不一致 {name}")
    runs[name] = rows


def checked(row, count):
    x = Counter(
        {
            k: int(v)
            for k, v in row.items()
            if k not in ("seed", "price", "version", "scope", "code", "sold_pct")
            and not k.endswith("_bp")
        }
    )
    if (
        (x["days"], x["events"]) != (125 * count, 120 * count)
        or x["eligible"] <= 0
        or x["next_sold"] < 0
    ):
        raise ValueError(f"股票日或次日分组数量异常 {row}")
    for k, v in totals(x).items():
        if ("" if v is None else round(v, 6)) != ("" if not row[k] else float(row[k])):
            raise ValueError(f"重算不符 {k} {v} {row[k]}")
    return x


def collect(rows):
    x = Counter()
    for r in rows:
        x.update(r)
    return x


def load(root, runs, left, right):
    names = {"both": left, "learn": right}
    with (root / "tail/seeds.csv").open() as f:
        seeds = index(
            csv.DictReader(f),
            ("price", "version", "code", "seed"),
            set(product(PRICES, names, ["all"], map(str, SEEDS))),
        )
    with (root / "tail/groups.csv").open() as f:
        groups = index(
            (r for r in csv.DictReader(f) if r["code"] == r["scope"] == "all"),
            ("price", "version"),
            set(product(PRICES, names)),
        )
    for alias, name in names.items():
        table = {}
        for p in PRICES:
            table[p] = {s: checked(seeds[p, alias, "all", str(s)], 1) for s in SEEDS}
            if collect(table[p].values()) != checked(groups[p, alias], len(SEEDS)):
                raise ValueError(f"逐种子合计不符 {p} {name}")
        attach(runs, name, table)


def overview(runs):
    rows, paired, joint = [], [], []
    gross = {}
    for p, (name, table), (scope, seeds) in product(
        PRICES, runs.items(), SCOPES.items()
    ):
        x = collect(table[p][s] for s in seeds)
        gross[p, name, scope] = x
        z = totals(x)
        rows.append(
            dict(
                price=p,
                version=name,
                scope=scope,
                unsold=x["eligible"] - x["next_sold"],
                **{k: z[k] for k in KEEP},
            )
        )
    for left, right in combinations(runs, 2):
        pair = {}
        for p, s in product(PRICES, SEEDS):
            r = score(runs[left][p][s], runs[right][p][s])
            pair[p, s] = r
            paired.append(dict(before=left, after=right, price=p, seed=s, **r))
        for s in SEEDS:
            pair["both", s] = {
                k: min(pair[p, s][k] for p in PRICES) for k in pair["200", s]
            }
        for p, (scope, seeds) in product((*PRICES, "both"), SCOPES.items()):
            prices = PRICES if p == "both" else (p,)
            agg = [score(gross[k, left, scope], gross[k, right, scope]) for k in prices]
            joint.append(
                dict(
                    before=left,
                    after=right,
                    price=p,
                    scope=scope,
                    n=len(seeds),
                    **collect(pair[p, s] for s in seeds),
                    gross_joint=min(x["joint"] for x in agg),
                    gross_guarded=min(x["guarded"] for x in agg),
                )
            )
    return rows, paired, joint


def legs(lines, lower):
    """O 受理无订单号，按当日、股票、账号、买入动机和提交拍核对成交上限。"""
    flow = defaultdict(Counter)
    orders = Counter()
    left = Counter()
    for line in lines:
        if not line.startswith("O,"):
            continue
        v = line.strip().split(",")
        day, tick, i = map(int, v[1:4])
        action, buy, sell = v[4:7]
        qty, owner = map(int, v[7:9])
        if not (
            1 <= day <= 25
            and 1 <= tick <= 255
            and 0 <= i < len(CODES)
            and qty > 0
            and buy in MOTIVES
        ):
            raise ValueError(f"逐笔事件异常 {line}")
        key = CODES[i], day
        x = flow[key]
        if action == "N":
            if len(v) != 9 or sell not in ("B", "S"):
                raise ValueError(f"受理方向异常 {line}")
            if sell == "B":
                orders[key, tick] += qty
                left[key, owner, buy, tick] += qty
                x[buy + "_accepted"] += qty
            continue
        if (
            len(v) != 15
            or action not in ("B", "S", "A")
            or sell not in MOTIVES
            or owner == int(v[9])
        ):
            raise ValueError(f"成交方向、动机或账户异常 {line}")
        submitted = int(v[10])
        k = key, owner, buy, submitted
        if submitted > tick or left[k] < qty:
            raise ValueError(f"买入超过受理量或引用未来委托 {line}")
        left[k] -= qty
        x[buy + "_filled"] += qty
        if action == "B":
            x[buy + "_active"] += qty
        if action == "A":
            x[buy + "_auction"] += qty
        if int(v[12]) == lower[key]:
            x[buy + "_lower_buy"] += qty
            x[sell + "_lower_sell"] += qty
    return flow, orders


def category(orders, qty):
    if not orders:
        return "old_fill" if qty else "no_buy_no_trade"
    return "new_fill" if qty else "new_no_trade"


CAUSES = ("no_candidate", "learning_zero", "budget_zero", "allowed")


def stages(lines, budget, *, reconcile=False):
    """Y 只记录现金与手数校验后仍有正股数的两条做 T 买入路径。"""
    candidates = {}
    limited = {}
    accepted = Counter()
    expected = Counter()
    for line in lines:
        if line.startswith("O,") and ",N,T,B," in line:
            _, d, t, i, _, _, _, qty, owner = line.strip().split(",")
            accepted[(int(d) - 1) * 255 + int(t), int(i), int(owner)] += int(qty)
            continue
        if not line.startswith(("Y,", "W28,")):
            continue
        kind, tick, i, owner, branch, *fields = line.strip().split(",")
        tick, i, owner = map(int, (tick, i, owner))
        key = tick, i, owner, branch
        if not (
            1 <= tick <= 25 * 255
            and 0 <= i < len(CODES)
            and 501 <= owner <= 525
            and branch in ("dip", "narrow")
        ):
            raise ValueError(f"做 T 候选越界 {line}")
        if kind == "Y":
            qty, _, _, _, revised = map(int, fields)
            if (
                key in candidates
                or not 0 <= revised <= qty
                or qty <= 0
                or qty % 100
                or revised % 100
            ):
                raise ValueError(f"重复候选或学习股数错误 {line}")
            candidates[key] = qty, revised
        else:
            threshold, initial, held, opened, pending, want, allowed = map(int, fields)
            room = max(0, initial * threshold // 1000 - opened - pending)
            if (
                not budget
                or key in limited
                or min(threshold, initial, held, opened, pending, want) < 0
                or opened > held
                or allowed != min(want, room) // 100 * 100
            ):
                raise ValueError(f"风险预算与允许股数不符 {line}")
            limited[key] = want, allowed
    if not candidates or (budget and limited.keys() != candidates.keys()):
        raise ValueError("缺做 T 候选或风险预算记录不配对")
    data = defaultdict(Counter)
    for k, (qty, revised) in candidates.items():
        tick, i, owner, _ = k
        day, minute = divmod(tick - 1, 255)
        want, allowed = limited[k] if budget else (revised, revised)
        if want != revised:
            raise ValueError(f"风险预算与退出学习输入不一致 {k}")
        expected[tick, i, owner] += allowed
        data[(CODES[i], day + 1), minute + 1].update(
            raw=qty, revised=revised, permitted=allowed
        )
    if reconcile and expected != accepted:
        raise ValueError(
            f"候选与做 T 受理不符 {(expected - accepted).most_common(2)} {(accepted - expected).most_common(2)}"
        )
    return data


def cause(counts):
    if not counts["raw"]:
        return "no_candidate"
    if not counts["revised"]:
        return "learning_zero"
    return "allowed" if counts["permitted"] else "budget_zero"


PREVIOUS = ("prior_floor", "prior_room", "prior_no_ask", "prior_bid", "prior_break")


def previous_state(tick, prior):
    """只看同半天上一拍的截面，不把集合竞价或午休前的报价当作连续观测。"""
    if tick in (16, 136):
        return "prior_break"
    floor, bid, ask = prior
    if (
        floor <= 0
        or (ask and ask < floor)
        or (bid and bid < floor)
        or (bid and ask and bid >= ask)
    ):
        raise ValueError(f"前拍盘口与价格下限冲突 {prior}")
    if bid:
        return "prior_bid"
    if not ask:
        return "prior_no_ask"
    return "prior_floor" if ask == floor else "prior_room"


def detail(job):
    name, stem, base = job
    dates, rows, _ = read_days(stem, 25)
    with stem.with_suffix(".csv").open() as f:
        bars = {(r["code"], dates.index(r["date"]) + 1): r for r in csv.DictReader(f)}
    with stem.with_suffix(".log").open() as f:
        flow, orders = legs(f, {k: int(r["lower"]) for k, r in bars.items()})
        f.seek(0)
        decisions = stages(f, name == "b", reconcile=True)
    previous = {}
    with stem.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            tick = int(r["tick"])
            if not 16 <= tick <= 252:
                continue
            key = r["code"], int(r["day"])
            if not r["bid"]:
                kind = category(orders[key, tick], int(r["qty"]))
                flow[key][kind] += 1
                if kind == "no_buy_no_trade":
                    stage = cause(decisions[key, tick])
                    flow[key][stage] += 1
                    if stage == "no_candidate":
                        flow[key][previous_state(tick, previous.get(key))] += 1
            previous[key] = (
                int(bars[key]["lower"]),
                int(r["bid"]) if r["bid"] else 0,
                int(r["ask"]) if r["ask"] else 0,
            )
    days = []
    stocks = []
    for code in CODES:
        summary = Counter()
        for d, date in enumerate(dates, 1):
            key = code, d
            x, y = rows[key], flow[key]
            for field, expected in [
                ("filled", x["qty"]),
                ("lower_buy", int(bars[key]["lower_qty"])),
                ("lower_sell", int(bars[key]["lower_qty"])),
            ]:
                if sum(y[m + "_" + field] for m in MOTIVES) != expected:
                    raise ValueError(f"买卖归因与日量不符 {key} {field}")
            if (
                sum(y[k] for k in GAPS) != x["missing_bid"]
                or y["T_filled"] != x["T_all"]
                or sum(y[k] for k in CAUSES) != y["no_buy_no_trade"]
                or sum(y[k] for k in PREVIOUS) != y["no_candidate"]
            ):
                raise ValueError(f"缺档拍数或机构做 T 交割不符 {key}")
            facts = {k: x[k] for k in MEASURES}
            facts.update({k: y[k] for k in FLOW + list(GAPS + CAUSES + PREVIOUS)})
            facts.update(
                T_absent=int(not y["T_accepted"]), lower_qty=int(bars[key]["lower_qty"])
            )
            days.append(dict(version=name, code=code, day=d, date=date, **facts))
            summary.update(facts)
        stocks.append(dict(version=name, code=code, **summary))
    check = collect(rows.values())
    for k in MEASURES:
        if check[k] != base[k]:
            raise ValueError(f"逐日合计与 2001 不符 {name} {k}")
    return dates, stocks, days


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("experiments", type=Path, nargs="+")
    opt = parser.parse_args()
    roots = opt.experiments
    if len(roots) > 3 or opt.out.exists():
        raise ValueError("需要按顺序提供 1 至 3 组相邻实验与全新输出目录")
    runs = {}
    for i, root in enumerate(roots):
        load(root, runs, VERSIONS[i], VERSIONS[i + 1])
    groups, paired, joint = overview(runs)
    stems = [roots[0] / "arm-316/2001", *(r / "arm-317/2001" for r in roots)]
    jobs = [
        (name, stem, runs[name]["200"][2001])
        for name, stem in zip(runs, stems, strict=True)
    ]
    print(f"2001 逐股核对 {len(jobs)} 路", flush=True)
    with ProcessPoolExecutor(len(jobs)) as pool:
        detail_rows = list(pool.map(detail, jobs))
    if len({tuple(dates) for dates, _, _ in detail_rows}) != 1:
        raise ValueError("2001 四版交易日历不一致")
    opt.out.mkdir()
    write(opt.out / "groups.csv", groups)
    write(opt.out / "paired.csv", paired)
    write(opt.out / "joint.csv", joint)
    write(
        opt.out / "stocks.csv", [row for _, stocks, _ in detail_rows for row in stocks]
    )
    write(opt.out / "days.csv", [row for _, _, days in detail_rows for row in days])


if __name__ == "__main__":
    main()
