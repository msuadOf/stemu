"""从成交方向和订单号重建实际扫盘，从分钟截面区分空簿、双边静默和下一次成交。"""

from collections import Counter
from pathlib import Path
from statistics import median
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r26.tail.tail import book  # noqa: E402


def motion(prints):
    """一只证券同一交易日的一组实成。以实际主动方的单号识别跨价成交。"""
    counts = Counter()
    active = {}
    prev_tick = 0
    prev_price = None
    for t, side, b, s, qty, buy, sell, bt, st, price, bo, so in prints:
        if (
            not (1 <= bt <= t and 1 <= st <= t and prev_tick <= t)
            or b not in ("T", "P", "H", "R")
            or s not in ("T", "P", "H", "R")
            or min(price, qty) <= 0
            or side not in ("A", "B", "S")
            or not (16 <= t <= 252 or t in (10, 255))
            or (side == "A") != (t in (10, 255))
        ):
            raise ValueError(f"成交方向、价格或时序错误 {side} {t} {price} {qty}")
        if prev_tick < 136 <= t:
            prev_price = None
        prev_tick = t
        if buy == sell:
            counts["own"] += qty
            continue
        if side == "A":
            continue
        if prev_price is not None:
            jump = 10000 * abs(price - prev_price)
            counts["pairs"] += 1
            counts["jump100"] += jump >= 100 * prev_price
            counts["jump_max_bp"] = max(counts["jump_max_bp"], jump / prev_price)
        prev_price = price
        owner, motive, submitted, serial = (
            (buy, b, bt, bo) if side == "B" else (sell, s, st, so)
        )
        ident = (owner, motive, t, side)
        if submitted != t:
            raise ValueError(f"主动单并非当拍申报 {serial} {submitted} {t}")
        if serial not in active:
            active[serial] = (ident, price, price, qty, 1)
        else:
            previous, first, last, size, levels = active[serial]
            if ident != previous or (price - last) * (1 if side == "B" else -1) < 0:
                raise ValueError(f"主动单身份、成交顺序或价格有误 {serial} {ident}")
            active[serial] = (ident, first, price, size + qty, levels + (price != last))
    by_tick = {}
    for (owner, motive, tick, side), first, last, qty, levels in active.values():
        owners, sides = by_tick.setdefault(tick, (set(), set()))
        owners.add(owner)
        sides.add(side)
        counts["active"] += 1
        counts[side + "_" + motive] += 1
        counts["active_buy" if side == "B" else "active_sell"] += qty
        counts["levels_max"] = max(counts["levels_max"], levels)
        if levels > 1:
            span = 10000 * abs(last - first)
            counts["sweeps"] += 1
            counts["sweep_qty"] += qty
            counts["sweep5"] += levels >= 5
            counts["sweep100"] += span >= 100 * first
            counts["spread_max_bp"] = max(counts["spread_max_bp"], span / first)
    for owners, sides in by_tick.values():
        if len(sides) == 2:
            counts["one_owner" if len(owners) == 1 else "two_owners"] += 1
    return counts


def liquidity(rows):
    """午休重置。按观察分钟计数的后续窗口可以重叠，不把前一拍收盘盘口当成本拍成交前盘口。"""
    counts = book(rows)
    for half in (rows[:120], rows[120:]):
        silent = quoted = penny = 0
        for i, (_, bid, ask, qty, *_) in enumerate(half):
            quiet = not qty
            both = bid is not None and ask is not None
            one = both and ask == bid + 1
            silent = silent + 1 if quiet else 0
            quoted = quoted + 1 if quiet and both else 0
            penny = penny + 1 if quiet and one else 0
            counts["silent60"] |= int(silent >= 60)
            counts["quoted60"] |= int(quoted >= 60)
            counts["penny60"] |= int(penny >= 60)
            counts["both"] += both
            counts["one"] += one
            counts["gap_sum"] += ask - bid if both else 0
            counts["missing_ask"] += ask is None
            if quiet and one and i + 15 < len(half):
                counts["one_windows"] += 1
                counts["one_trade1"] += half[i + 1][3] > 0
                counts["one_trade15"] += any(r[3] for r in half[i + 1 : i + 16])
    return counts


def paired(deltas):
    """增量极值按同一个种子配对，另算去掉单个正、负极值后的净变动。"""
    if not deltas:
        raise ValueError("没有可比种子")
    lo = min(deltas, key=deltas.__getitem__)
    hi = max(deltas, key=deltas.__getitem__)
    total = sum(deltas.values())
    return dict(
        less=sum(x < 0 for x in deltas.values()),
        same=sum(x == 0 for x in deltas.values()),
        more=sum(x > 0 for x in deltas.values()),
        median_delta=median(deltas.values()),
        sum_delta=total,
        min_seed=lo,
        min_delta=deltas[lo],
        max_seed=hi,
        max_delta=deltas[hi],
        without_max=total - deltas[hi],
        without_min=total - deltas[lo],
    )
