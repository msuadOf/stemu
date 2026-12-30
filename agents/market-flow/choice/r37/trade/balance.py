"""核对 R37 做 T 的实成、个人库存变化和已知无量后的报价。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r36/trade"))
from t_queue import check, read, read_minutes, stamp, summarize, write  # noqa: E402


def prior_quiet(t, i, silent):
    # 仅看决策前已经收完的 15 分钟，午间和隔夜不拼接。
    u = stamp(t)
    check(16 <= u <= 252, t)
    if u < 31 or 136 <= u < 151:
        return False
    return silent[t - 1, i][0] >= 15


def measure(orders, silent, updates=()):
    n = Counter()
    days = defaultdict(Counter)
    period = Counter()
    for x in orders:
        q = sum(qty for _, qty in x.fills)
        check(all(qty > 0 for _, qty in x.fills) and 0 <= q <= x.qty, x)
        if q:
            side = "buy" if x.buy else "sell"
            n[side] += q
            days[(x.t - 1) // 255, x.owner, x.i][side] += q
            period[x.owner, x.i] += q if x.buy else -q
            if x.initial_taker:
                kind = "active"
            elif x.first == x.t:
                kind = "passive"
            else:
                kind = "close" if stamp(x.first) == 255 else "later"
            n[kind] += 1
        if not prior_quiet(x.t, x.i, silent):
            continue
        n["prior"] += 1
        same, other = (
            (x.before_bid, x.before_ask) if x.buy else (x.before_ask, x.before_bid)
        )
        crossed = other > 0 and (x.limit >= other if x.buy else x.limit <= other)
        better = same > 0 and (x.limit > same if x.buy else x.limit < same)
        check(not x.initial_taker or crossed, x)
        n["prior_cross"] += int(crossed)
        improved = x.reason != "Aborted" and not crossed and better
        n["prior_better"] += int(improved)
        if (x.t, x.i, x.owner, x.buy) in updates:
            n["prior_changed"] += 1
            n["prior_changed_better"] += int(improved)
            n["prior_changed_filled"] += int(bool(q))
        if q:
            n["prior_" + kind] += 1
    for row in days.values():
        b, s = row["buy"], row["sell"]
        n["daily_abs"] += abs(b - s)
        n["both" if b and s else "only_buy" if b else "only_sell"] += 1
    for delta in period.values():
        n["net_buy" if delta > 0 else "net_sell"] += abs(delta)
    n["period_abs"] = n["net_buy"] + n["net_sell"]
    check(
        n["buy"] - n["sell"] == n["net_buy"] - n["net_sell"]
        and n["period_abs"] <= n["daily_abs"] <= n["buy"] + n["sell"],
        n,
    )
    return n


def process(job):
    root, v, arm, seed = job
    stem = root / v / f"arm-{arm}" / str(seed)
    silent, _ = read_minutes(stem)
    orders, updates = read(stem, {})
    check(bool(updates) == (v == "t_queue"), stem)
    n, _, _ = summarize(orders, updates, silent, False)
    n.update(measure(orders.values(), silent, updates))
    check(n["active"] + n["passive"] + n["later"] + n["close"] == n["filled"], stem)
    return v, arm, seed, n


def rate(n, d):
    check(0 <= n <= d, n, d)
    return round(n * 100 / d, 4) if d else ""


def record(n):
    gross = n["buy"] + n["sell"]
    cols = (
        "orders filled aborted active passive later close buy sell both only_buy only_sell daily_abs period_abs "
        "net_buy net_sell quiet15 quiet15_repeat quiet15_filled prior prior_cross "
        "prior_better prior_active prior_passive prior_later prior_close "
        "sent improved_top changed_filled prior_changed prior_changed_better prior_changed_filled"
    )
    return dict(
        **{k: n[k] for k in cols.split()},
        fill_pct=rate(n["filled"], n["orders"]),
        daily_pct=rate(gross - n["daily_abs"], gross),
        period_pct=rate(gross - n["period_abs"], gross),
        quiet15_pct=rate(n["quiet15_filled"], n["quiet15"]),
        prior_pct=rate(
            n["prior_active"]
            + n["prior_passive"]
            + n["prior_later"]
            + n["prior_close"],
            n["prior"],
        ),
    )


def main(root, out):
    seeds = list(map(int, (root / "log/seeds").read_text().split()))
    check(len(set(seeds)) == len(seeds) == 7, seeds)
    versions = ("cage_wide10", "wait_budget", "combo", "t_queue")
    jobs = product([root], versions, (16, 316), seeds)
    totals = defaultdict(Counter)
    rows = []
    print("做 T 逐单复核，56 局，14 路", flush=True)
    with ProcessPoolExecutor(14) as pool:
        for v, arm, seed, n in pool.map(process, jobs):
            totals[v, arm].update(n)
            rows.append(dict(version=v, arm=arm, seed=seed, **record(n)))
    out.mkdir()
    write(out / "seeds.csv", rows)
    write(
        out / "summary.csv",
        [dict(version=v, arm=a, **record(n)) for (v, a), n in totals.items()],
    )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
