"""从 R25 仅重评旧轨迹还原首笔成交前的可见盘口与实际成交通路。"""

import csv


def rerun(minutes):
    book = [
        r
        for r in minutes
        if r["day"] == "31" and r["code"] == "000812" and int(r["tick"]) <= 16
    ]
    if [int(r["tick"]) for r in book] != list(range(1, 17)) or any(
        int(r["qty"]) for r in book
    ):
        raise ValueError("第 17 拍前不应已有实成或缺拍")
    ask = int(book[-1]["ask"])
    prev = {int(r["prev"]) for r in book}
    if len(prev) != 1 or ask <= 0:
        raise ValueError("昨收不同或缺少拍前卖一")
    return prev.pop(), ask


def verify(minutes, log):
    previous, ask = rerun(minutes)
    decisions = []
    accepted = []
    fills = []
    sellers = set()
    for line in log:
        if line.startswith("M,7667,512,"):
            decisions.append(tuple(map(int, line.split(",")[3:])))
        if not line.startswith("O,31,"):
            continue
        v = line.strip().split(",")
        if v[3] != "0":
            continue
        tick = int(v[2])
        if v[4] == "N":
            if tick == 17 and v[5:7] == ["T", "B"] and v[8] == "512":
                accepted.append(int(v[7]))
            continue
        if v[4] == "S" and v[5] == "T" and v[8] == "512" and v[10] == "17":
            if v[9] == "512" or tick <= 17:
                raise ValueError("需为异户跨拍被动成交")
            fills.append((tick, int(v[7]), int(v[12]), int(v[13])))
        if v[4] == "B" and v[11] == "16" and int(v[12]) == ask and v[9] != "512":
            sellers.add(int(v[9]))
    ((buy, stamp, now, price, close, h, revised, other, actual),) = decisions
    (qty,) = accepted
    if not (
        price == close == previous
        and not any([revised, other, actual])
        # 255 拍夹具中第 31 日第 17 拍为第 7201 个交易分钟。
        and 0 <= stamp < now == 30 * 240 + 1
        and 0 < h < 10000
        and (now - stamp - 240) * h >= 960000
        and buy > close
        and 0 < ask < close
        and (close - ask) * 10000 >= close * h
    ):
        raise ValueError("观察价、重评进度或风险判断不同")
    if (
        not sellers
        or not fills
        or len({(f[2], f[3]) for f in fills}) != 1
        or not 0 < fills[0][2] < ask
        or any(f[1] <= 0 for f in fills)
        or sum(f[1] for f in fills) != qty
    ):
        raise ValueError("缺少异户卖出、同一真实买单或完全成交")
    return f"""<p>取 R25 仅参考价重评轨迹，单独复算第 31 日第 17 拍。下列判断仅适用于当时的同一份盘口。</p>
    <div class="facts"><article>风控观察价<strong>{price / 100:.2f} 元</strong>首笔成交前仍为昨收</article>
    <article>拍前卖一<strong>{ask / 100:.2f} 元</strong>较昨收低 {(close - ask) * 100 / close:.2f}%</article>
    <article>512 户风险门槛<strong>{h / 100:.2f}%</strong>以卖一复算会暂停</article>
    <article>实际被动买入<strong>{qty:,} 股 · {fills[0][2] / 100:.2f} 元</strong>第 {fills[0][0]}–{fills[-1][0]} 拍分笔成交</article></div>
    <p>事后核对可见卖盘，账户 {"、".join(map(str, sorted(sellers)))} 在第 16 拍提交的卖单后来在该档成交。后续成交仅用于验证，当时的风控无法预知。</p>"""


def read(root):
    stem = root / "../astra-r25/long/decay/2001"
    with (
        stem.with_suffix(".minute").open() as mins,
        stem.with_suffix(".log").open() as log,
    ):
        proof = verify(csv.DictReader(mins), log)
    quotes = []
    for name, arm in [("main", "main"), ("可见价风控", "visible")]:
        with (root / f"bug/long/{arm}/2001.minute").open() as f:
            previous, ask = rerun(csv.DictReader(f))
        quotes.append(f"{name} 昨收 {previous / 100:.2f} 元，卖一 {ask / 100:.2f} 元")
    return (
        proof
        + '<p id="replay">本轮两次独立回放同日同拍前也均无成交。'
        + "。".join(quotes)
        + "。两条市场路径已经分化。</p>"
    )
