"""从候选与主线的逐笔原表重建市场最大跳价、跨档数量和跨价跨度样本。"""

from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from math import isclose
from pathlib import Path
import argparse

from recount import CODES, PRICES, read, decode, write


def endpoints(first, last, qty):
    result = {"active_qty": qty}
    for prefix, p in (("first", first), ("last", last)):
        t, side, b, s, q, buyer, seller, _, _, price, bo, so = p
        owner, motive, serial = (buyer, b, bo) if side == "B" else (seller, s, so)
        for key, value in dict(
            tick=t,
            price=price,
            qty=q,
            side=side,
            owner=owner,
            motive=motive,
            order=serial,
        ).items():
            result[prefix + "_" + key] = value
    return result


def find(points, field, peak):
    previous = None
    orders = defaultdict(list)
    for p in points:
        if p[1] == "A" or p[5] == p[6]:
            continue
        if field == "jump_max_bp" and previous and not previous[0] < 136 <= p[0]:
            jump = 10_000 * abs(p[9] - previous[9]) / previous[9]
            if isclose(jump, peak, abs_tol=1e-6):
                return endpoints(previous, p, None)
        previous = p
        orders[p[10] if p[1] == "B" else p[11]].append(p)
    for rows in orders.values():
        first, last = rows[0], rows[-1]
        if (
            field == "levels_max"
            and len({p[9] for p in rows}) == peak
            or field == "spread_max_bp"
            and isclose(10_000 * abs(last[9] - first[9]) / first[9], peak, abs_tol=1e-6)
        ):
            return endpoints(first, last, sum(p[4] for p in rows))
    raise ValueError(f"没有逐笔证据 {field} {peak}")


def source_path(root, version, price, reference):
    """按组名选取同一组左、右臂。历史 R29 仅供单边卖一组使用。"""
    path = {"ask": root.parent / "astra-r29/trial", "main": root / reference}.get(
        version, root / version
    )
    arm = PRICES[price] + int(version != "main")
    return path / f"arm-{arm}"


def replay(job):
    root, r, reference = job
    stem = source_path(root, r["version"], r["price"], reference) / r["seed"]
    dates = sorted({x["date"] for x in read(stem.with_suffix(".csv"))})
    day = dates.index(r["date"]) + 1
    idx = CODES.index(r["code"])
    points = []
    with stem.with_suffix(".log").open() as f:
        for line in f:
            if not line.startswith(f"O,{day},"):
                continue
            _, _, _, i, kind, _ = line.split(",", 5)
            if int(i) == idx and kind in ("B", "S"):
                points.append(decode(line)[2])
    return r | find(points, r["field"], float(r["peak"]))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--reference", default="base", help="含 arm-16、arm-316 对照数据的目录名"
    )
    args = parser.parse_args()
    output = args.output
    jobs = [
        (args.root, r, args.reference)
        for r in read(output / "peaks.csv")
        if r["scope"] == "all"
    ]
    print(f"12 路按成交单号重查 {len(jobs)} 个尾部样本", flush=True)
    with ProcessPoolExecutor(12) as workers:
        write(output / "examples.csv", list(workers.map(replay, jobs)))
