"""复核做 T 信号、散户价格保护和方向子单撤单条件。价格为分，股数为单边股数。"""

from books import opportunity, classify, paired

PATIENT = {"PersonalAnalysis", "TakeProfit", "BreakEvenRelief", "Pullback"}


def check(ok, *data):
    if not ok:
        raise ValueError(data)


def t_decision(values):
    (
        bid,
        ask,
        last,
        prev,
        avg,
        anchor,
        ref,
        dev,
        vel,
        pending,
        n,
        pause,
        held,
        sellable,
        cash,
    ) = map(int, values)
    paired(bid, ask)
    check(
        held >= 100
        and min(cash, sellable, n) >= 0
        and pause in (0, 1)
        and pending in (0, 1),
        values,
    )
    check(max(1, (prev + avg) // 2) == anchor, values)
    if n == 0:
        check(
            last == prev and ref == opportunity(last, anchor, bid, ask, pending), values
        )
    else:
        check(ref == last, values)
    calc, _ = classify(anchor, ref, vel)
    check(calc == dev, values)
    if sellable >= 100 and (dev >= 40 or vel >= 35):
        branch = "sell"
    elif cash and (dev <= -40 or vel <= -35):
        branch = "pause" if pause else "buy"
    else:
        branch = "flat"
    return dict(
        bid=bid,
        ask=ask,
        obs=last,
        prev=prev,
        avg=avg,
        anchor=anchor,
        ref=ref,
        dev=dev,
        vel=vel,
        pending=pending,
        trades=n,
        pause=pause,
        branch=branch,
    )


def protected(reason, desired, quote, reference, cost):
    if not quote or reason not in PATIENT:
        return quote
    if desired > 0:
        return min(quote, reference + 1)
    floor = (
        max(cost, reference - 1)
        if reason in ("TakeProfit", "BreakEvenRelief")
        else reference - 1
    )
    return max(quote, floor)


def crosses(side, px, bid, ask):
    check(side in ("Buy", "Sell"), side)
    return 0 < ask <= px if side == "Buy" else 0 < px <= bid


def retail(values):
    style, action, reason, *args = values
    desired, executable, bid, ask, pending, cancel = map(int, args[:6])
    tier, prob = map(float, args[6:8])
    ref, quote, limit, cost, count = map(int, args[8:])
    paired(bid, ask)
    check(
        pending in (0, 1)
        and cancel in (0, 1)
        and 0 <= count <= 2
        and cancel <= pending,
        values,
    )
    check(not pending or count == 0, values)
    if desired:
        check(0 <= tier < 1 and 0 <= prob <= 1, values)
    else:
        check(tier == prob == -1 and not count, values)
    side = "Buy" if desired > 0 else "Sell" if desired < 0 else "-"
    if limit:
        check(protected(reason, desired, quote, ref, cost) == limit, values)
    wants = tier < prob
    raw_cross = bool(desired) and crosses(side, quote, bid, ask)
    willing = bool(desired) and crosses(side, limit, bid, ask)
    check(not willing or raw_cross, values)
    if not desired:
        result = "hold"
    elif pending:
        result = "cancel" if cancel else "keep"
    elif not count:
        result = "empty"
    elif not wants:
        result = "passive"
    elif not raw_cross:
        result = "no_counter"
    elif not willing:
        result = "guard"
    else:
        result = "cross"
    return dict(
        style=style,
        reason=reason,
        action=action,
        side=side,
        desired=desired,
        executable=executable,
        bid=bid,
        ask=ask,
        pending=pending,
        cancel=cancel,
        tier=tier,
        prob=prob,
        ref=ref,
        quote=quote,
        limit=limit,
        cost=cost,
        count=count,
        wants=int(wants),
        raw_cross=int(raw_cross),
        willing=int(willing),
        result=result,
    )


def wire(stock, serial):
    check(0 <= stock < 5 and 0 <= serial < (1 << 32), stock, serial)
    return (stock << 32) | serial


def check_candidate(values):
    stock, owner, plan, serial = map(int, values[:4])
    side = values[4]
    px, target, qty, bid_qty, ask_qty, guard, score, action = map(int, values[5:])
    check(
        side in ("Buy", "Sell") and min(px, target, qty) > 0 and action in (0, 1),
        values,
    )
    if side == "Buy":
        check(
            score > 0
            and px + 1 == target <= guard
            and bid_qty > qty
            and ask_qty >= qty,
            values,
        )
    else:
        check(
            score < 0
            and px - 1 == target >= guard
            and ask_qty > qty
            and bid_qty >= qty,
            values,
        )
    return dict(
        stock=stock,
        owner=owner,
        plan=plan,
        order=wire(stock, serial),
        side=side,
        px=px,
        target=target,
        qty=qty,
        bid_qty=bid_qty,
        ask_qty=ask_qty,
        guard=guard,
        score=score,
        action=action,
    )
