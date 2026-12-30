"""R38 离线回放。按订单号拼接原始限价、成交双腿和拍末盘口。"""

import csv
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r35.zeros.silence import order_role
from r37.gallery.gallery import (
    CODES,
    TICKS,
    arrivals,
    cards,
    check,
    confirm_move,
    encode,
    frame,
    join,
    mark,
    observed,
    reconcile,
)


def before(pts):
    """只数同一半日内已结束、两侧有价且无成交的连续分钟。"""
    check([p[0] for p in pts] == TICKS, "日内时钟不完整")
    result = {}
    run = 0
    for tick, _, qty, bid, ask, *_ in pts:
        if tick in (16, 136):
            run = 0
        result[tick] = run
        run = run + 1 if bid and ask and not qty else 0
    return result


def ledger(lines, stock, quiet):
    """按订单计做 T 命中，集合仅数开盘实成。Execution 的 taker 和 maker 固定为买、卖腿。"""
    quotes = {}
    orders = {}
    active = set()
    filled = Counter()
    opening = Counter()
    ended = {}
    for line in lines:
        if line.startswith("N31,"):
            _, tick, k, phase, price, side, q, bid, ask = line.split(",")
            oid = int(k)
            check(
                oid not in quotes
                and price.startswith("Fixed(")
                and price.endswith(")"),
                line,
            )
            quotes[oid] = (
                int(tick),
                phase,
                side,
                int(q),
                int(price[6:-1]),
                int(bid),
                int(ask),
            )
        if not line.startswith("F31,"):
            continue
        _, day, t, raw = line.split(",", 3)
        ((kind, e),) = json.loads(raw).items()
        if e["code"] != stock:
            continue
        t = int(t)
        if kind == "Submitted":
            oid = e["order"]
            check(oid not in orders, line)
            orders[oid] = (int(day), t, e)
        elif kind == "Execution":
            q = int(e["qty"])
            for side, oid in [("Buy", e["taker"]), ("Sell", e["maker"])]:
                check(oid in orders and orders[oid][2]["side"] == side and q > 0, line)
                check(oid in quotes, line)
                limit = quotes[oid][4]
                p = int(e["price_cents"])
                check(p <= limit if side == "Buy" else p >= limit, limit, line)
                filled[oid] += q
                if t == 10:
                    check(e["side"] is None, line)
                    opening[oid] += q
                elif side == e["side"]:
                    active.add(oid)
        elif kind == "Terminated":
            oid = e["order"]
            check(
                oid not in ended
                and oid in orders
                and int(e["qty"]) + filled[oid] == int(orders[oid][2]["qty"]),
                line,
            )
            ended[oid] = e["reason"]
        else:
            raise ValueError(line)
    auction = []
    actions = defaultdict(list)
    n = hit = direct = 0
    for oid, (day, t, e) in orders.items():
        check(oid in quotes, "缺送达快照", oid)
        tick, phase, side, q, p, bid, ask = quotes[oid]
        check(
            (tick, side, q) == ((day - 1) * 255 + t, e["side"], int(e["qty"]))
            and filled[oid] <= q,
            e,
        )
        owner = int(e["account"])
        role = order_role(owner, e["plan"])
        if t <= 10:
            check(phase == "CallAuction", oid)
            style = reason = ""
            if role == "R":
                retail = e["motive"]["Retail"]
                style, reason = retail["style"], retail["reason"]
            auction.append([owner, role, side[0], p, q, opening[oid], style, reason])
        elif role == "T" and 16 <= t <= 252:
            check(phase == "Continuous" and e["motive"] == "InstitutionIntraday", oid)
            n += 1
            hit += filled[oid] > 0
            direct += oid in active
            label = "排队"
            if ended.get(oid) == "Aborted":
                label = "未受理"
            elif oid in active:
                label = "主动"
            elif bid and bid < p < ask:
                label = "内移"
            elif filled[oid]:
                label = "被动实成"
            if label in ("内移", "主动") or quiet.get(t, 0) >= 15:
                actions[t].append(
                    [
                        owner,
                        side[0],
                        p,
                        q,
                        filled[oid],
                        bid,
                        ask,
                        label,
                        quiet.get(t, 0),
                    ]
                )
    return dict(auction=auction, actions=dict(actions), tStats=[n, hit, direct])


def revisions(lines, stock):
    """保留改变拟报价的决策。它们可能仍被本人挂单冲突、资金或数量约束阻止。"""
    out = defaultdict(list)
    for line in lines:
        if not line.startswith(("TG38,", "Q38,")):
            continue
        src, t, i, who, side, *values = line.split(",")
        if int(i) != stock:
            continue
        owner = int(who)
        tick = (int(t) - 1) % 255 + 1
        check(
            side in ("Buy", "Sell") and 501 <= owner <= 525 and 16 <= tick <= 252, line
        )
        old, new, *rest = map(int, values)
        if old == new:
            continue
        if src == "TG38":
            last, bid, ask, _ = rest
            out[tick].append([owner, side[0], old, new, last, bid, ask])
        else:
            bid, ask, net, _, age, _, _, _ = rest
            out[tick].append([owner, side[0], old, new, None, bid, ask, net, age])
    return dict(out)


def inventory(changes, legs):
    """用 O 的实际成交独立重算决策前做 T 净额，并附上拍末净额。"""
    net = Counter()
    out = defaultdict(list)
    for t, trades in zip(TICKS, legs, strict=True):
        rows = changes.get(t, [])
        for row in rows:
            if row[4] is None:
                check(net[row[0]] == row[7], "排队重估时净额不符", t, row, net)
        for _, buyer, br, seller, sr, q, _ in trades:
            if br == "T":
                net[buyer] += q
            if sr == "T":
                net[seller] -= q
        for row in rows:
            out[t].append([*row, net[row[0]]] if row[4] is None else row)
    return dict(out)


def check_opening(auction, legs):
    """开盘限价单的买卖成交股数，分别按账户与公开成交复核。"""
    fills = Counter()
    for who, _, side, _, _, qty, *_ in auction:
        fills[who, side] += qty
    for _, buyer, _, seller, _, qty, _ in legs:
        fills[buyer, "B"] -= qty
        fills[seller, "S"] -= qty
    check(not any(fills.values()), "开盘实成与逐笔不符", fills)


def load(job):
    root, v, arm, seed, items = job
    _, charts = cards.read((root / v, arm, seed, 25))
    events = {d: [] for d, _ in items}
    with (root / v / f"arm-{arm}/{seed}.log").open("rb") as f:
        keys = tuple(f"{kind},{d},".encode() for d in events for kind in ["O", "F31"])
        for line in f:
            if line.startswith(keys):
                d = int(line.split(b",", 2)[1])
            elif line.startswith((b"N31,", b"TG38,", b"Q38,")):
                d = (int(line.split(b",", 2)[1]) - 1) // 255 + 1
            else:
                continue
            if d in events:
                events[d].append(line.decode())
    out = {}
    for d, code in items:
        stock = CODES.index(code)
        lines = events[d]
        row = frame(charts[seed, d, code], lines, d, stock)
        data, _ = observed(lines, d, stock)
        row["new"] = [x[:2] for x in data["new"]]
        row.update(ledger(lines, stock, before(row["pts"])))
        check_opening(row["auction"], row["legs"][0])
        row["jumps"] = arrivals(lines, stock)
        row["revisions"] = inventory(revisions(lines, stock), row["legs"])
        row["pts"] = [[p[1], p[3], p[4]] for p in row["pts"]]
        row["initial"] = charts[seed, 1, code]["prev"]
        row["path"] = [
            [c["pts"][0][1] if c["pts"][0][3] else None, c["close"]]
            for c in (charts[seed, k, code] for k in range(1, 26))
        ]
        out[d, code] = row
    return out


PAIRS = {
    "t_cost_guard": (
        "combo",
        "t_cost_guard",
        "做 T 两项",
        "同时加入做 T 的成交代价检查与排队重估。",
    ),
    "guard_only": (
        "combo",
        "guard_only",
        "成交代价",
        "机构做 T 跨价前，按观察价、同侧报价和个人风险阈值检查成交代价。",
    ),
    "queue_only": (
        "combo",
        "queue_only",
        "排队重估",
        "机构按本人做 T 净成交、排队年龄和外部挂量，评估窄价差内的一分让价。",
    ),
    "auction_reason": (
        "combo",
        "auction_reason",
        "开盘判断",
        "散户因仓位风险在开盘集合申报时，按个人追价倾向限制单次股数。",
    ),
    "combined": (
        "combo",
        "combined",
        "三项叠加",
        "同时改变机构做 T 的两项判断与开盘委托。",
    ),
    "both_cost": (
        "cost_combo",
        "both_cost",
        "已有散户预算",
        "两侧均开启 R37 的散户冲击实验，右侧再改机构做 T。",
    ),
    "queue_after_guard": (
        "guard_only",
        "t_cost_guard",
        "保护后再让价",
        "两侧都检查做 T 的成交代价。右侧再考虑本人净成交、排队年龄和外部挂量。",
    ),
    "auction_wait": (
        "wait_budget",
        "auction_wait",
        "旧组开盘",
        "在 R37 等待与预算组中，散户因仓位风险在开盘集合申报时，按个人追价倾向限制单次股数。",
    ),
    "t_wait": (
        "wait_budget",
        "t_wait",
        "旧组做 T",
        "沿用 R37 等待与预算组，只改变机构做 T 两项判断。",
    ),
}
SHARED = tuple(k for k in PAIRS if k not in ("auction_wait", "t_wait"))
SEEDS = {
    name: tuple(
        map(
            int,
            (Path(__file__).resolve().parents[2] / "r37/lab" / file)
            .read_text()
            .split(),
        )
    )
    for name, file in [("main", "seeds"), ("confirm", "confirm")]
}
ARMS = (16, 316)
FOCUS = [
    (("confirm", 16, 536622037, 7, "600101"), "做 T 断档", 77, "t_cost_guard"),
    (("main", 316, 1397048164, 14, "300260"), "开盘跳空", 10, "auction_wait"),
    (
        ("main", 316, 1280031652, 10, "600101"),
        "无量后的主动卖出",
        57,
        "queue_after_guard",
    ),
]


def key_for(batch, r):
    arm, seed, d, c = int(r["arm"]), int(r["seed"]), int(r["day"]), r["code"]
    check(
        arm in ARMS and seed in SEEDS[batch] and 1 <= d <= 25 and c in CODES, batch, r
    )
    return batch, arm, seed, d, c


def versions(batch):
    return list(
        dict.fromkeys(
            v for k in (SHARED if batch == "confirm" else PAIRS) for v in PAIRS[k][:2]
        )
    )


def checked(batch, rows):
    out = {}
    for r in rows:
        k = int(r["arm"]), r["version"]
        check(k not in out, k)
        out[k] = r
    # R37 base 仅用于核对财报，若随汇总导出，必须两种价档都在且各仅出现一次。
    references = {k for k in out if k[1] == "base"}
    if references:
        check(
            references == {(a, "base") for a in ARMS},
            batch,
            "财报参照价档不全",
            references,
        )
        for k in references:
            del out[k]
    expected = {(a, v) for a in ARMS for v in versions(batch)}
    check(out.keys() == expected, batch, "组别缺失或多余", out.keys() ^ expected)
    return out


def scale_table(rows):
    data = {}
    for r in rows:
        d, a, n, size = int(r["days"]), int(r["arm"]), int(r["retail"]), r["size"]
        k = d, a, n, size
        minutes = int(r["minutes"])
        check(
            k not in data
            and minutes == d * 3 * 5 * 237
            and abs(int(r["zero"]) * 100 / minutes - float(r["zero_pct"])) < 0.001,
            r,
        )
        data[k] = [
            *k,
            float(r["zero_pct"]),
            int(r["two"]),
            int(r["missing_bid"]),
            int(r["jump100"]),
            float(r["day_all_p50"]),
            float(r["cash_total_yuan"]),
        ]
    expected = {
        (d, a, n, "small") for d in [1, 3] for a in ARMS for n in [500, 2000, 5000]
    }
    expected.update((1, a, 20000, size) for a in ARMS for size in ["small", "web"])
    check(data.keys() == expected, "规模阶梯不全或重复", data.keys() ^ expected)
    return [data[k] for k in sorted(data)]


def read(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def market_rows(root, batch):
    stats = root / "all"
    summary, market, fill = (
        checked(batch, read(stats / path))
        for path in ["summary.csv", "final/market.csv", "fill/market.csv"]
    )
    for a in ARMS:
        for v in versions(batch):
            row = summary[a, v]
            m, f = market[a, v], fill[a, v]
            key = key_for(batch, row)
            check(int(m["days"]) == 875 and int(m["minutes"]) == 207375, m)
            for field in ["zero_pct", "two", "day_all_p50", "minute_p90", "jump100"]:
                check(abs(float(row[field]) - float(m[field])) < 0.0001, row, m)
            n, hit, direct = (int(f[k]) for k in ["t_orders", "t_filled", "t_active"])
            check(
                0 <= direct <= hit <= n
                and n > 0
                and abs(hit * 100 / n - float(row["t_pct"])) < 0.0001,
                row,
            )
            pair = next(k for k, w in PAIRS.items() if v in w[:2])
            yield (
                key,
                row,
                pair,
                [
                    batch,
                    a,
                    v,
                    float(m["zero_pct"]),
                    int(m["two"]),
                    hit,
                    n,
                    direct,
                    float(m["day_all_p50"]),
                    float(m["minute_p90"]),
                    int(m["jump100"]),
                    mark(row),
                ],
            )


def html(data):
    template = Path(__file__).with_name("gallery.html").read_text()
    check(template.count("__DATA__") == 1, "需要唯一的数据入口")
    result = template.replace("__DATA__", encode(data))
    check(len(result.encode()) < 1000000, "超出体积限制", len(result.encode()))
    return result


def assemble(root):
    roots = {"main": root, "confirm": root / "confirm"}
    market = [row for batch, path in roots.items() for row in market_rows(path, batch)]
    cases = {}
    for key, label, t, pair in FOCUS:
        cases[key] = [label, t, pair, list(versions(key[0]))]
    for key, r, pair, _ in market:
        label = r["version"] + " 最大单跌"
        group = cases.setdefault(key, [label, int(r["tick"]), pair, []])[-1]
        group.extend(v for v in PAIRS[pair][:2] if v not in group)
    # 一份日志只打开一次，按股票日选取对应逐笔流。仅在首要案例同时展示全部实验。
    jobs = defaultdict(list)
    for (batch, a, s, d, c), (*_, vv) in cases.items():
        for v in vv:
            jobs[batch, v, a, s].append((d, c))
    print(len(cases), "例", len(jobs), "份日志，16 路并行核验", flush=True)
    daily = {}
    for batch, path in roots.items():
        for r in read(path / "all/final/daily.csv"):
            if r["version"] == "base":
                continue
            k = key_for(batch, r), r["version"]
            check(k not in daily, k)
            daily[k] = r
    records = defaultdict(dict)
    args = [(roots[b], v, a, s, items) for (b, v, a, s), items in jobs.items()]
    with ProcessPoolExecutor(16) as pool:
        for (batch, v, a, s), data in zip(jobs, pool.map(load, args), strict=True):
            for (d, c), r in data.items():
                key = batch, a, s, d, c
                reconcile(r, daily[key, v])
                records[key][v] = r
    payload = []
    for key, (label, t, pair, vv) in cases.items():
        rows = records[key]
        check(set(rows) == set(vv), key)
        join(list(rows.values()), key[3], len(vv))
        payload.append([[*key, label, t, pair], rows])
    summary = []
    for key, r, pair, metrics in market:
        confirm_move(records[key][r["version"]]["legs"], r)
        summary.append([*metrics, list(cases).index(key), int(r["tick"]), pair])
    return payload, summary


def scale_slice(points, trades):
    """规模样本保留拍末价、成交量和首笔。前笔仅在同半日连续竞价内比较。"""
    rows = []
    last = None
    for (t, p, qty, bid, ask, *_), legs in zip(points, trades, strict=True):
        if t in (10, 16, 136, 255):
            last = None
        first = None
        if legs and t not in (10, 255):
            side, b, br, s, sr, q, price = legs[0]
            who, role = (b, br) if side == "B" else (s, sr)
            first = [side, who, role, q, price]
        rows.append([p, qty, bid, ask, last, first])
        if first:
            last = p
    return rows


def scale_path(job):
    """单独读取规模样本。账户编号会随人数变化，角色取 O 逐笔，不套用 500 人编号。"""
    root, n, size = job
    seed, arm, code = 1397048164, 16, "300260"
    path = (
        root
        / "ladder"
        / ("web" if n == 20000 else "core")
        / ("web" if size == "web" else str(n))
    )
    _, charts = cards.read((path, arm, seed, 1 if n == 20000 else 3))
    lines = []
    header = []
    with (path / "arm-16" / f"{seed}.log").open("rb") as f:
        for line in f:
            if (
                line.startswith(b"O,1,")
                or line.startswith(b"F31,1,")
                and b'"Execution"' in line
            ):
                lines.append(line.decode())
            elif line.startswith(b"S38,"):
                header.append(line.decode().strip().split(","))
    check(
        len(header) == 1
        and header[0][1:4] == [str(seed), str(arm), str(n)]
        and header[0][-1] == size,
        path,
    )
    stock = CODES.index(code)
    r = frame(charts[seed, 1, code], lines, 1, stock)
    jumps = arrivals(lines, stock)
    pts = scale_slice(r["pts"], r["legs"])
    if size == "web":
        check(
            pts[TICKS.index(92)][4:] == [3169, ["S", 86, "R", 100, 2960]]
            and jumps[92][0] == [3169, 2960, 2960, 3169, False],
            path,
        )
    return [n, size, r["prev"], pts]


def export(root, out):
    payload, summary = assemble(root)
    scale = scale_table(read(root / "scale-out/market.csv"))
    jobs = [(root, n, size) for d, a, n, size, *_ in scale if d == 1 and a == 16]
    print("5 路核验规模样本", flush=True)
    with ProcessPoolExecutor(5) as pool:
        paths = list(pool.map(scale_path, jobs))
    check(len({row[2] for row in paths}) == 1, "规模样本初价不一致")
    text = html([payload, summary, PAIRS, scale, paths])
    out.mkdir()
    (out / "index.html").write_text(text)
    print(
        len(text.encode()),
        "字节",
        len(payload),
        "个股票日",
        sum(len(rows) for _, rows in payload),
        "条路径",
    )


if __name__ == "__main__":
    export(*map(Path, sys.argv[1:]))
