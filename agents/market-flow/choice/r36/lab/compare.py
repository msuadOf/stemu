"""按同种子同尺度配对，核对散户订单分母和逐笔汇总，再报告各项变化。"""

import csv
from pathlib import Path
import sys
from statistics import median
from itertools import product

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r31.lab import market as m

PARENTS = {
    "budget_t": "wait_t",
    "budget_queue": "budget_t",
    "budget_all": "combined",
    "flip_open": "wide10",
    "wait_open": "wide10",
    "t_open": "wide10",
    "flip_test": "cage_wide10",
    "wait_adapt": "cage_wide10",
    "t_adapt": "cage_wide10",
    "hot_test": "cage_wide10",
    "hot_base": "base",
    "hot_bp": "bp_offset",
    "inst_test": "remember",
    "pair": "wait_adapt",
    "wait_t": "wait_adapt",
    "pair_t": "pair",
    "combined": "pair_t",
    "wait_budget": "wait_adapt",
    "wait_drop": "cage_wide10",
    "wait_review": "cage_wide10",
    "t_queue": "cage_wide10",
}
KEYS = "zero_pct two missing_bid frozen60 no_trade day_all_p50 minute_p90 spread_p50 jump100 minute_p50 day_all_p99 moving_pct quiet15 quiet_max pairs".split()
ORDERS = "retail_pct retail_zero_pct retail_orders retail_filled retail_zero_orders retail_zero_filled retail_active retail_same_passive retail_later retail_close retail_pct15 retail_rejected t_pct t_active t_pct15".split()


def require(ok, *reason):
    if not ok:
        raise ValueError(reason)


def require_keys(rows, keys):
    expected = set(keys)
    require(set(rows) == expected, set(rows) ^ expected)


def join(market, orders):
    row = {**market, **orders}
    for prefix, a, b in [
        ("retail_", "filled", "orders"),
        ("retail_zero_", "filled", "orders"),
        ("", "zero", "minutes"),
    ]:
        n, d = int(row[prefix + a]), int(row[prefix + b])
        require(
            0 <= n <= d
            and d > 0
            and round(100 * n / d, 4)
            == float(row[prefix + "pct" if prefix else "zero_pct"]),
            prefix,
            n,
            d,
        )
    for k in ["filled", "orders"]:
        require(int(row["retail_zero_" + k]) <= int(row["retail_" + k]), k)
    return row


def matched(a, b, k):
    require_keys(b, a)
    require(len(a) == 7, len(a))
    deltas = [float(b[s][k]) - float(a[s][k]) for s in a]
    return (
        sum(x < 0 for x in deltas),
        deltas.count(0),
        sum(x > 0 for x in deltas),
        round(median(deltas), 5),
    )


def read(path, by_seed):
    out = {}
    with path.open() as f:
        for r in csv.DictReader(f):
            key = (r["version"], int(r["arm"]))
            if by_seed:
                key += (int(r["seed"]),)
            require(key not in out, path, key)
            out[key] = r
    return out


def main(data, orders, output):
    output.mkdir()
    markets = read(data / "market.csv", False)
    versions = list(dict.fromkeys(v for v, a in markets))
    seeds = {}
    for name, by_seed in [("market.csv", False), ("seeds.csv", True)]:
        fields = read(data / name, by_seed)
        fills = read(orders / name, by_seed)
        require_keys(
            fields,
            product(versions, [16, 316], m.SEEDS)
            if by_seed
            else product(versions, [16, 316]),
        )
        require_keys(fills, fields)
        out = []
        for key, r in fields.items():
            row = join(r, fills[key])
            require(int(row["days"]) == (125 if by_seed else 875), key)
            entry = {
                k: row[k]
                for k in ["version", "arm"]
                + (["seed"] if by_seed else [])
                + KEYS
                + ORDERS
            }
            if by_seed:
                seeds.setdefault(key[:2], {})[key[-1]] = entry
            out.append(entry)
        m.write(output / name, out)
    out = []
    for v in versions:
        if v not in PARENTS:
            continue
        parent = PARENTS[v]
        for a in (16, 316):
            for k in KEYS + ORDERS:
                down, equal, up, mid = matched(seeds[parent, a], seeds[v, a], k)
                out.append(
                    dict(
                        version=v,
                        parent=parent,
                        arm=a,
                        field=k,
                        down=down,
                        same=equal,
                        up=up,
                        median_delta=mid,
                    )
                )
    m.write(output / "changes.csv", out)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
