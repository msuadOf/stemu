"""沿用 R15、R16 的分时指标，主试验树无需依赖历史 worktree。"""

import csv
from math import ceil, fsum

BUCKETS = ("open_call", "first", "morning", "afternoon", "late", "close_call")


def pct(a, b):
    return 100 * a / b if b else None


def quantile(values, p):
    return sorted(values)[ceil(len(values) * p / 100) - 1] if values else None


def measure(rows):
    if len(rows) != 255:
        raise ValueError("每个股票日需要 255 拍")
    qty = amount = own = total_buy = total_sell = 0
    zero = two = visible = flat = silent = 0
    cross = above = below = triples = zig = liquid_triples = liquid_zig = 0
    peak5 = peak5_all = 0
    peak5_tick = None
    current = tail = last_cont = None
    gaps = []
    abs_sum = max_abs = 0.0
    for i, (t, p, q, m, b, a, same, buy, sell) in enumerate(rows, 1):
        continuous = 16 <= t <= 252
        if (
            t != i
            or min(q, m, same, buy, sell) < 0
            or same > q
            or (p is None) != (q == 0)
            or (m == 0) != (q == 0)
            or any(x is not None and x <= 0 for x in (p, b, a))
            or (b is not None and a is not None and b >= a)
            or (continuous and q != same + buy + sell)
            or (not continuous and t not in (10, 255) and q)
            or (not continuous and (b is not None or a is not None or buy or sell))
        ):
            raise ValueError(f"第 {i} 拍价格、盘口或成交量不符 {rows[i - 1]}")
        if t in (1, 136):
            win_all = 0
        win_all += q
        if t >= (6 if t <= 135 else 141):
            win_all -= rows[t - 6][2]
        peak5_all = max(peak5_all, win_all)
        qty += q
        amount += m
        own += same
        if q:
            current = p
        if not continuous:
            continue
        if t in (16, 136):
            prev = before = None
            still = quiet = side = win = 0
        if b is not None and a is not None:
            gaps.append(a - b)
        total_buy += buy
        total_sell += sell
        two += bool(buy and sell)
        zero += q == 0
        quiet = 0 if q else quiet + 1
        silent = max(silent, quiet)
        win += q
        start = 16 if t <= 135 else 136
        if t - start >= 5:
            win -= rows[t - 6][2]
        if t - start >= 4 and win > peak5:
            peak5, peak5_tick = win, t
        if current is None:
            continue
        if t == 225:
            tail = current
        if t == 252:
            last_cont = current
        visible += 1
        still = still + 1 if current == prev else 1
        flat = max(flat, still)
        if before is not None:
            triples += 1
            reversal = current == before and abs(current - prev) == 1
            zig += reversal
            if q and rows[t - 2][2] and rows[t - 3][2]:
                liquid_triples += 1
                liquid_zig += reversal
        before, prev = prev, current
        difference = current * qty - amount
        above += difference > 0
        below += difference < 0
        if difference:
            sign = 1 if difference > 0 else -1
            cross += side == -sign
            side = sign
        gap = 10000 * abs(difference) / amount
        abs_sum += gap
        max_abs = max(gap, max_abs)
    buckets = dict(
        zip(
            BUCKETS,
            (
                sum(r[2] for r in rows[i:j])
                for i, j in [
                    (0, 15),
                    (15, 45),
                    (45, 135),
                    (135, 225),
                    (225, 252),
                    (252, 255),
                ]
            ),
            strict=True,
        )
    )
    cont = qty - buckets["open_call"] - buckets["close_call"]
    return dict(
        **buckets,
        qty=qty,
        amount=amount,
        cont=cont,
        own=own,
        buy=total_buy,
        sell=total_sell,
        two=two,
        zero=zero,
        active=237 - zero,
        visible=visible,
        flat=flat,
        silent=silent,
        triples=triples,
        zig=zig,
        liquid_triples=liquid_triples,
        liquid_zig=liquid_zig,
        cross=cross,
        above=above,
        below=below,
        abs_sum=abs_sum,
        max_abs=max_abs if visible else None,
        end_gap_bp=10000 * (current * qty - amount) / amount if qty else None,
        tail_bp=10000 * (current - tail) / tail if tail else None,
        call_bp=10000 * (current - last_cont) / last_cont if last_cont else None,
        peak5=peak5,
        peak5_tick=peak5_tick,
        peak5_all=peak5_all,
        peak_pct=pct(peak5, cont),
        peak_all_pct=pct(peak5_all, qty),
        max1_pct=pct(max(row[2] for row in rows), qty),
        close=current,
        quoted=len(gaps),
        gaps=gaps,
    )


def combine(rows):
    def total(key):
        return sum(r[key] for r in rows)

    n = len(rows)
    continuous = total("cont")
    qty = total("qty")
    gaps = [v for r in rows for v in r["gaps"]]
    visible = total("visible")
    tail = [r["tail_bp"] for r in rows if r["tail_bp"] is not None]
    result = dict(
        days=n,
        no_trade=sum(not r["qty"] for r in rows),
        no_cont=sum(not r["cont"] for r in rows),
        two=total("two"),
        qty=qty,
        cont=continuous,
        own_pct=pct(total("own"), qty),
        opening_pct=pct(total("open_call") + total("first"), qty),
        am_pct=pct(total("morning"), qty),
        pm_pct=pct(total("afternoon"), qty),
        closing_pct=pct(total("late") + total("close_call"), qty),
        open_call_pct=pct(total("open_call"), qty),
        close_call_pct=pct(total("close_call"), qty),
        **{k + "_cont_pct": pct(total(k), continuous) for k in BUCKETS[1:-1]},
        zero_pct=pct(total("zero"), 237 * n),
        visible=visible,
        flat_max=max(r["flat"] for r in rows),
        silent_max=max(r["silent"] for r in rows),
        triples=total("triples"),
        zig=total("zig"),
        zig_pct=pct(total("zig"), total("triples")),
        liquid_triples=total("liquid_triples"),
        liquid_zig=total("liquid_zig"),
        liquid_zig_pct=pct(total("liquid_zig"), total("liquid_triples")),
        above_pct=pct(total("above"), visible),
        below_pct=pct(total("below"), visible),
        vwap_abs_bp=fsum(r["abs_sum"] for r in rows) / visible if visible else None,
        no_cross=sum(r["visible"] > 0 and not r["cross"] for r in rows),
        quoted=len(gaps),
        missing_pct=pct(n * 237 - len(gaps), n * 237),
        tail_days=len(tail),
        tail_ge100=sum(t >= 100 for t in tail),
        tail_le_100=sum(t <= -100 for t in tail),
    )
    for p in (50, 90, 99):
        result[f"gap_p{p}"] = quantile(gaps, p)
    for k in (
        "flat",
        "silent",
        "cross",
        "max_abs",
        "peak_pct",
        "peak_all_pct",
        "max1_pct",
        "tail_bp",
        "call_bp",
    ):
        valid = [
            r[k]
            for r in rows
            if r[k] is not None and (r["visible"] or k not in ("flat", "cross"))
        ]
        for p in (50, 95, 99):
            result[f"{k}_p{p}"] = quantile(valid, p)
    return result


def write(path, rows):
    with path.open("w", newline="") as f:
        out = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        out.writeheader()
        for r in rows:
            out.writerow(
                {k: round(v, 6) if isinstance(v, float) else v for k, v in r.items()}
            )


def aggregate(rows):
    if not rows or any(r["prev"] <= 0 for r in rows):
        raise ValueError("缺少股票日或昨收非正")
    out = combine(rows)
    # 分钟数加权，必须先逐条换算再取分位。无报价时沿用缺值。
    spreads = sorted(gap * 10000 / r["prev"] for r in rows for gap in r["gaps"])
    for p in (50, 90, 99):
        out[f"gap_bp_p{p}"] = (
            spreads[ceil(len(spreads) * p / 100) - 1] if spreads else None
        )
    for p in (10, 50, 90):
        out[f"prev_cents_p{p}"] = quantile([r["prev"] for r in rows], p)
        out[f"close_cents_p{p}"] = quantile(
            [r["close"] for r in rows if r["close"] is not None], p
        )
    out["flat60"] = sum(r["flat"] >= 60 for r in rows)
    out["silent60"] = sum(r["silent"] >= 60 for r in rows)
    out["visible_days"] = sum(r["visible"] > 0 for r in rows)
    # 每次反转只计一条腿的幅度，一分钱来回合计幅度为两倍。
    zig_sum = fsum(10000 * r["liquid_zig"] / r["prev"] for r in rows)
    out["zig_step_bp"] = zig_sum / out["liquid_zig"] if out["liquid_zig"] else None
    out["zig_load_bp"] = (
        zig_sum / out["liquid_triples"] if out["liquid_triples"] else None
    )
    for k, n in zip(BUCKETS[1:-1], (30, 90, 90, 27), strict=True):
        out[k + "_rate"] = pct(sum(r[k] for r in rows), out["cont"] * n)
    out["late_minus_pm"] = (
        out["late_rate"] - out["afternoon_rate"] if out["cont"] else None
    )
    return out
