"""隔离一次原本已经有复核动机的观察。只打开研究开关，不生成任何申报。"""

from pathlib import Path


def decide(rows, day):
    options = []
    for line in rows:
        if not line.startswith("CR30,"):
            continue
        (
            _,
            tick,
            stock,
            owner,
            plan,
            serial,
            side,
            price,
            target,
            qty,
            bids,
            asks,
            guard,
            score,
            active,
        ) = line.strip().split(",")
        if int(active):
            raise ValueError("对照路径出现实验撤单")
        d, t = divmod(int(tick) - 1, 255)
        if d + 1 != day or int(stock) != 3:
            continue
        if int(serial) >= 2**32 or int(serial) < 0 or not 16 <= t + 1 <= 252:
            raise ValueError(line)
        options.append(
            dict(
                tick=t + 1,
                order=(int(stock) << 32) | int(serial),
                account=int(owner),
                plan=int(plan),
                side=side,
                price=int(price),
                target=int(target),
                qty=int(qty),
                bids=int(bids),
                asks=int(asks),
                guard=int(guard),
                score=int(score),
            )
        )
    return min(options, key=lambda r: (r["tick"], r["order"])) if options else None


def prefix(line, day, tick):
    if line.startswith(("L,", "I,")):
        return int(line.split(",", 2)[1]) < day
    if line.startswith(("O,", "F30,")):
        _, d, t, _ = line.split(",", 3)
        return (int(d), int(t)) < (day, tick)
    return False


def receipt_prefix(lines, day, tick):
    """保留干预前五股的申报、成交、交割以及 600101 的交易部收件、定价、终止明细。"""
    boundary = (day - 1) * 255 + tick
    pending = {}
    for line in lines:
        if line.startswith("N30,"):
            _, t, order, _ = line.split(",", 3)
            if order in pending:
                raise ValueError(f"重复受理 {order}")
            pending[order] = int(t) < boundary
            if pending[order]:
                yield line
        elif line.startswith(("J30,", "K30,")):
            _, order, _ = line.split(",", 2)
            if order not in pending:
                raise ValueError(f"未找到委托 {order}")
            if pending.pop(order):
                yield line
        elif prefix(line, day, tick):
            yield line
    if pending:
        raise ValueError(f"有委托无回执 {list(pending)[:3]}")


def patch(original):
    s = original
    for old, new in [
        (
            "ticket.remaining,u8::from(reconsider::enabled()));",
            "ticket.remaining,u8::from(reconsider::selected(snapshot.tick, id.0)));",
        ),
        (
            "if reconsider::enabled() {\n                        cancels_out.push(",
            "if reconsider::selected(snapshot.tick, id.0) {\n                        cancels_out.push(",
        ),
    ]:
        if s.count(old) != 1:
            raise ValueError(f"无法唯一匹配复核分支 {old}")
        s = s.replace(old, new)
    return s


if __name__ == "__main__":
    p = Path("packages/engine/src/runtime/group/chain_decision.rs")
    q = p.with_name("reconsider.rs")
    s = patch(p.read_text())
    extra = Path(__file__).with_name("selected.rs").read_text()
    if "fn selected(" in q.read_text():
        raise ValueError("禁止重复覆盖同一探针")
    p.write_text(s)
    q.write_text(q.read_text() + "\n" + extra)
