"""只对同一交易时段、同一账户与证券且估值区间不变的相邻观察做配对。"""

from value import score


def nearest(price, low, high):
    """保留现价分母、边界规则和半偶舍入，把区间外锚点换成最近端点。"""
    if not 0 < low <= high:
        raise ValueError(f"端点无序 {low} {high}")
    point = min(high, max(low, price))
    return score(price, point, point)


def review(line):
    """取方向计划复审后的 P29。当前五股固定夹具要求逐项有综合分。"""
    name, tick, idx, owner, style, value, ready, threshold, _, direction, _, _ = (
        line.strip().split(",")
    )
    if not (
        name == "P29"
        and ready in ("ready", "missing", "unused")
        and direction in ("Buy", "Sell", "none")
        and -10_000 <= int(value) <= 10_000
        and 0 < int(threshold) <= 10_000
    ):
        raise ValueError(f"方向复审记录不符 {line}")
    return (int(tick), int(idx), int(owner)), (
        style,
        int(value),
        ready,
        int(threshold),
        direction,
    )


def compare(prev, current, threshold):
    """返回 None 表示不可比，空字典表示可比但未跨界，其余返回跨界详情。"""
    if prev is None:
        return None
    before, p0, lo0, hi0, s0, b0 = prev
    after, p1, lo1, hi1, s1, b1 = current
    if before >= after:
        raise ValueError(f"相邻观察没有按时间递增 {prev} {current}")
    day0, tick0 = divmod(before - 1, 255)
    day1, tick1 = divmod(after - 1, 255)
    if day0 != day1 or (tick0 < 135 <= tick1) or (lo0, hi0) != (lo1, hi1):
        return None
    a = (p0 > hi0) - (p0 < lo0)
    b = (p1 > hi1) - (p1 < lo1)
    if a == b:
        return {}
    if a and b:
        edge = "skip"
    elif a:
        edge = "upper_in" if a > 0 else "lower_in"
    else:
        edge = "upper_out" if b > 0 else "lower_out"

    def tier(total):
        return (total >= threshold) - (total <= -threshold)

    x, y = nearest(p0, lo0, hi0), nearest(p1, lo1, hi1)
    return dict(
        edge=edge,
        before=before,
        after=after,
        price_before=p0,
        price_after=p1,
        low=lo0,
        high=hi0,
        score_before=s0,
        score_after=s1,
        nearest_before=x,
        nearest_after=y,
        composite_before=b0,
        composite_after=b1,
        threshold=threshold,
        jump=abs(s1 - s0),
        nearest_jump=abs(y - x),
        one_cent=abs(p1 - p0) == 1,
        saturated=max(abs(s0), abs(s1)) == 10_000,
        tier_change=tier(b0) != tier(b1),
    )


EXTRA = (
    "missing_at_buy",
    "missing_at_sell",
    "missing_no_plan",
    "missing_buy_no_plan",
    "pairs",
    "skip",
    "upper_in",
    "upper_out",
    "lower_in",
    "lower_out",
    "crossings",
    "saturated",
    "one_cent",
    "tier_change",
    "jump_sum",
    "nearest_jump_sum",
)


def edge_counts(evt):
    if evt is None:
        return {}
    if not evt:
        return {"pairs": 1}
    if evt["edge"] == "skip":
        return dict(pairs=1, skip=1)
    return dict(
        pairs=1,
        crossings=1,
        **{evt["edge"]: 1},
        saturated=int(evt["saturated"]),
        one_cent=int(evt["one_cent"]),
        tier_change=int(evt["tier_change"]),
        jump_sum=evt["jump"],
        nearest_jump_sum=evt["nearest_jump"],
    )


def review_counts(record, style, status):
    observed, composite, ready, threshold, direction = record
    expected = {"valid": "ready", "MethodDisabled": "unused"}.get(status, "missing")
    if observed != style or ready != expected:
        raise ValueError(f"复审和基本面信念不符 {record} {style} {status}")
    if ready != "missing":
        return {}
    return dict(
        missing_at_buy=int(composite >= threshold),
        missing_at_sell=int(composite <= -threshold),
        missing_no_plan=int(direction == "none"),
        missing_buy_no_plan=int(composite >= threshold and direction == "none"),
    )
