"""R37 七个留出种子。逐笔对账后把两档行情、主动买入复核与技术分写入单页。"""

import csv
import json
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r36.gallery.gallery import (
    CODES,
    TICKS,
    cards,
    check,
    encode,
    frame,
    join,
    observed,
    parse,
    read_summary,
    reconcile,
    stamp,
)
from r36.wait.review import next_dip

SEEDS = (
    1280031652,
    1314615930,
    1397048164,
    1433503720,
    1519688749,
    1914086027,
    1991101971,
)
VERSIONS = (
    "base",
    "cage_wide10",
    "wait_adapt",
    "wait_budget",
    "intent_hold",
    "tech_div",
    "combo",
)
PAIRS = {
    "total": (
        "base",
        "wait_budget",
        "全程变化",
        "原始基线与完整等待实验，包含多项配置变化。",
    ),
    "cage": (
        "base",
        "cage_wide10",
        "报价组合",
        "同时改变心理报价、观察频率、价格笼子等设置。",
    ),
    "wait": (
        "cage_wide10",
        "wait_budget",
        "等待反馈",
        "加入个人排队经验，价差超过本人预算时折减等待增加的紧迫性。",
    ),
    "budget": (
        "wait_adapt",
        "wait_budget",
        "仅加预算",
        "两侧都有排队反馈，右侧根据价差与本人预算折减新增紧迫性。",
    ),
    "intent_hold": (
        "wait_budget",
        "intent_hold",
        "买入记忆",
        "主动买入后 15 拍内再因同一风险理由减仓，先检查新增风险。",
    ),
    "tech_div": (
        "wait_budget",
        "tech_div",
        "技术分歧",
        "按本人趋势与技术权重解读均线和 RSI，保持技术分项总权重。",
    ),
    "combo": (
        "wait_budget",
        "combo",
        "两项叠加",
        "在等待反馈与预算上同时加入买入记忆、技术权重差异。",
    ),
}


def intentions(rows, active, actual, held):
    """按本人、同股、主动买入拍去重，复核按首次出现记，不把目标等同于申报。"""
    bought = defaultdict(int)
    prices = {}
    for t, owner, shares, price in active:
        bought[t, owner] += shares
        prices[t, owner] = price
    pending = {}
    seen = set()
    out = []
    for r in sorted(rows, key=lambda r: (r.tick, r.owner)):
        t, who = stamp(r.tick), r.owner
        k = t, who
        check(k not in seen, "复核重复", r)
        seen.add(k)
        if who in pending:
            start = pending.pop(who)
            result = next_dip(start, r.tick, r.reason, r.want)
            if result:
                old = stamp(start), who
                orders = actual.get(k, [])
                check(
                    len(orders) == r.intents
                    and all((side == "B") == (r.want > 0) for _, side in orders),
                    r,
                    orders,
                )
                action = {"add": "继续买", "reduce": "反手", "other": "其他"}[result]
                if k in held:
                    check(
                        r.want == 0 and held[k] == (start, prices[old]), r, held[k], old
                    )
                    action = "保留"
                out.append(
                    [
                        old[0],
                        t,
                        who,
                        bought[old],
                        r.want,
                        sum(q for q, _ in orders),
                        action,
                    ]
                )
        if k in bought:
            check(
                r.want > 0
                and r.intents
                and sum(q for q, side in actual[k] if side == "B") >= bought[k],
                k,
            )
            if r.style == "DipBuyer" and r.reason == "PositionRisk":
                pending[who] = r.tick
    check(bought.keys() <= seen, "主动买入找不到同户决策", bought.keys() - seen)
    return out


def technical(lines, personal):
    """同一拍同一户可能被重复求值，同值仅数一次。显示最高分和最低分的个人权重。"""
    by_tick = defaultdict(dict)
    for line in lines:
        _, tick, owner, _, style, trend, tech, score = line.split(",")
        tick, who, a, b, value = map(int, (tick, owner, trend, tech, score))
        check(
            style in {"Dormant", "LongTerm", "Noise", "DipBuyer", "Momentum", "Panic"},
            line,
        )
        check(tick % 60 == 0 and 1 <= who <= 500 and a >= 0 and b > 0, line)
        row = [who, style, a if personal else 7, b if personal else 3, value]
        prev = by_tick[stamp(tick)].setdefault(who, row)
        check(row == prev, line, prev)
    result = {}
    for t, rows in by_tick.items():
        ordered = sorted(rows.values(), key=lambda x: (x[-1], x[0]))
        scores = {x[-1] for x in ordered}
        check(personal or len(scores) == 1, "固定权重下技术分不一致", rows)
        result[t] = [len(rows), len(scores), ordered[0], ordered[-1]]
    return result


def load(job):
    root, v, a, s, d, c = job
    _, charts = cards.read((root / v, a, s, 25))
    i = CODES.index(c)
    rows, events, signals, held = [], [], [], {}
    start = (d - 1) * 255
    with (root / v / f"arm-{a}/{s}.log").open("rb") as f:
        keys = (f"F31,{d},".encode(), f"O,{d},".encode())
        for line in f:
            if line.startswith(keys):
                events.append(line.decode())
            elif line.startswith((b"R31,", b"T37,", b"I37,")):
                tick = int(line.split(b",", 2)[1])
                if not start + 16 <= tick <= start + 252:
                    continue
                if line.startswith(b"R31,"):
                    if int(line.split(b",", 9)[8]) == i:
                        rows.append(parse(line.decode()))
                elif int(line.split(b",", 4)[3]) == i:
                    if line.startswith(b"T37,"):
                        signals.append(line.decode())
                    else:
                        t, who, _, old, before, now, price, _, stress, hold = map(
                            int, line.split(b",")[1:]
                        )
                        if hold:
                            check(
                                before == now and not stress and 0 < t - old <= 15, line
                            )
                            held[stamp(t), who] = old, price
    r = frame(charts[s, d, c], events, d, i)
    data, actual = observed(events, d, i)
    r.update(data)
    active = [
        (t, owner, q, p)
        for t, legs in zip(TICKS, r["legs"], strict=True)
        for side, owner, role, _, _, q, p in legs
        if side == "B" and role == "R"
    ]
    r["reviews"] = intentions(rows, active, actual, held)
    fills = sold(events, i)
    for row in r["reviews"]:
        _, t, who, _, _, sent, action = row
        qty = fills[t, who] if action == "反手" else None
        check(qty is None or qty <= sent, row, qty)
        row.append(qty)
    r["tech"] = technical(signals, v in ("tech_div", "combo"))
    r["jumps"] = arrivals(events, i)
    return r


def mark(row):
    p, q, a, b = (int(row[k]) for k in ("prior", "price", "prior_tick", "tick"))
    check(0 < q < p and 16 <= a <= b <= 252 and not a < 136 <= b, row)
    diff = 10000 * (q - p) / p
    check(abs(float(row["drop_bp"]) - diff) <= 0.000051, row)
    return diff


def html(data):
    template = Path(__file__).with_name("gallery.html").read_text()
    check(template.count("__DATA__") == 1, "图廊数据入口不唯一")
    text = template.replace("__DATA__", encode(data))
    check(len(text.encode()) < 1_000_000, "图廊超过体积限制", len(text.encode()))
    return text


def sold(events, stock):
    """按原始申报拍与卖方账户归入当日后续成交，含收盘集合。"""
    fills = defaultdict(int)
    for line in events:
        if line.startswith("O,"):
            x = line.split(",")
            if int(x[3]) == stock and x[4] != "N" and x[6] == "R":
                fills[int(x[11]), int(x[9])] += int(x[7])
    return fills


def arrivals(lines, stock):
    """盘口取主动单送达前快照。逐笔顺序独立取 O，用订单编号配对，区分同一单扫档。"""
    snaps = {}
    trades = []
    jumps = defaultdict(list)
    for line in lines:
        if line.startswith("F31,") and '"Execution"' in line:
            _, _, t, raw = line.split(",", 3)
            e = json.loads(raw)["Execution"]
            if e["code"] == stock and e["side"] is not None:
                key = int(t), e["taker"], e["maker"]
                check(key not in snaps, e)
                snaps[key] = e
        if line.startswith("O,"):
            x = line.split(",")
            if x[4] in ("B", "S") and int(x[3]) == stock:
                trades.append(x)
    last = None
    for x in trades:
        t, p, b, s = map(int, (x[2], x[12], x[13], x[14]))
        key = t, b, s
        check(key in snaps, key)
        e = snaps.pop(key)
        check(
            e["side"][0] == x[4]
            and int(e["qty"]) == int(x[7])
            and int(e["price_cents"]) == p,
            x,
            e,
        )
        order = b if x[4] == "B" else s
        if (
            last is not None
            and not last[0] < 136 <= t
            and 100 * abs(p - last[1]) >= last[1]
        ):
            bid, ask = [
                None if e["before"][k] is None else int(e["before"][k])
                for k in ("bid_cents", "ask_cents")
            ]
            sweep = last[2] == order
            check(sweep or p == (bid if x[4] == "S" else ask), x, e)
            jumps[t].append([last[1], p, bid, ask, sweep])
        last = t, p, order
    check(not snaps, "缺失逐笔", len(snaps))
    return dict(jumps)


def confirm_move(trades, row):
    expected = tuple(int(row[k]) for k in ("prior_tick", "prior", "tick", "price"))
    events = [
        (t, leg[-1])
        for t, legs in zip(TICKS, trades, strict=True)
        for leg in legs
        if 16 <= t <= 252
    ]
    check(
        any((*x, *y) == expected for x, y in zip(events, events[1:])),
        "最大下跌两笔并不相邻",
        row,
    )


def select(rows):
    """固定首例和同股低价对照，再纳入每组最大下跌。缺席的种子按价档补充第 14 日。"""
    cases = {}

    def add(a, s, d, c, title, t, pair):
        check(
            s in SEEDS
            and c in CODES
            and a in (16, 316)
            and 1 <= d <= 25
            and 16 <= t <= 252
            and pair in PAIRS,
            a,
            s,
            d,
            c,
            pair,
        )
        cases.setdefault((a, s, d, c), [a, s, d, c, title, t, pair])

    add(16, SEEDS[0], 1, "300260", "低吸后四拍", 32, "intent_hold")
    add(316, SEEDS[0], 1, "600101", "技术分歧", 60, "tech_div")
    add(16, SEEDS[0], 1, "600101", "同股原价", 60, "tech_div")
    for a, v in sorted(rows, key=lambda k: (VERSIONS.index(k[1]), k[0])):
        r = rows[a, v]
        pair = next(
            k
            for k, (left, right, *_) in PAIRS.items()
            if v in (left, right) and k != "total"
        )
        add(
            a,
            int(r["seed"]),
            int(r["day"]),
            r["code"],
            f"{v} 最大单跌",
            int(r["tick"]),
            pair,
        )
    for s in SEEDS:
        for a in (16, 316):
            if not any(row[:2] == [a, s] for row in cases.values()):
                add(a, s, 14, "600101", "第 14 日", 45, "intent_hold")
    return list(cases.values())


def summary(root):
    rows = {}
    with (root / "summary.csv").open() as f:
        for row in csv.DictReader(f):
            if row["version"] not in VERSIONS:
                continue
            k = int(row["arm"]), row["version"]
            check(k not in rows, k)
            rows[k] = row
    result = []
    for a, v, *metrics in read_summary(root, VERSIONS):
        r = rows[a, v]
        fields = "zero_pct two retail_pct retail_zero_pct missing_bid frozen60 no_trade day_all_p50 minute_p90 spread_p50 jump100".split()
        check(
            all(
                abs(float(r[name]) - n) < 0.0001
                for name, n in zip(fields, metrics, strict=True)
            ),
            r,
            metrics,
        )
        reversed_n, reviewed = int(r["reversed"]), int(r["reviewed"])
        check(
            0 <= reversed_n <= reviewed
            and reviewed > 0
            and abs(100 * reversed_n / reviewed - float(r["reverse_pct"])) < 0.0001,
            r,
        )
        result.append([a, v, *metrics, reversed_n, reviewed, mark(r)])
    check(len(result) == len(rows), "版本重复或缺失")
    return result, rows


def dots(key, market, orders, follow):
    out = []
    for s in SEEDS:
        m, f, c = (part[*key, s] for part in (market, orders, follow))

        def pct(r, n, d):
            a, b = int(r[n]), int(r[d])
            check(b > 0 and 0 <= a <= b, r)
            return round(100 * a / b, 4)

        check(int(m["minutes"]) == 125 * 237, m)
        out.append(
            [
                s,
                pct(m, "zero", "minutes"),
                int(m["two"]),
                pct(f, "retail_filled", "retail_orders"),
                pct(c, "reversed", "reviewed"),
                int(m["missing_bid"]),
                int(m["jump100"]),
            ]
        )
    return out


def seed_panel(stats):
    parts = []
    for name in ("final", "fill", "follow"):
        data = {}
        with (stats / name / "seeds.csv").open() as f:
            for r in csv.DictReader(f):
                key = int(r["arm"]), r["version"], int(r["seed"])
                if key[1] in VERSIONS:
                    check(
                        key not in data and key[0] in (16, 316) and key[2] in SEEDS, key
                    )
                    data[key] = r
        parts.append(data)
    return {a: {v: dots((a, v), *parts) for v in VERSIONS} for a in (16, 316)}


def export(root, out, stats):
    check(
        tuple(map(int, (root / "log/seeds").read_text().split())) == SEEDS,
        "留出种子不符",
    )
    market, rows = summary(stats)
    cases = select(rows)
    with (stats / "final/daily.csv").open() as f:
        days = {}
        for r in csv.DictReader(f):
            key = r["version"], int(r["arm"]), int(r["seed"]), int(r["day"]), r["code"]
            check(key not in days, key)
            days[key] = r
    jobs = [(root, v, *case[:4]) for case in cases for v in VERSIONS]
    print(f"核对 {len(cases)} 个案例的 {len(jobs)} 条路径，16 路并行", flush=True)
    with ProcessPoolExecutor(16) as pool:
        data = list(pool.map(load, jobs))
    payload = []
    n = len(VERSIONS)
    for i, case in enumerate(cases):
        records = join(data[n * i : n * (i + 1)], case[2], n)
        group = dict(zip(VERSIONS, records, strict=True))
        for v, r in group.items():
            reconcile(r, days[v, *case[:4]])
            # 分时只保存末价与盘口，时钟和分方向成交量由浏览器从逐笔还原。
            r["pts"] = [[p[1], p[3], p[4]] for p in r["pts"]]
        payload.append([case, group])
        print(
            i,
            case,
            [(v, len(g["reviews"]), len(g["jumps"])) for v, g in group.items()],
            flush=True,
        )
    for line in market:
        a, v = line[:2]
        row = rows[a, v]
        idx = next(
            i
            for i, c in enumerate(cases)
            if c[:4] == [a, int(row["seed"]), int(row["day"]), row["code"]]
        )
        confirm_move(payload[idx][1][v]["legs"], row)
        line.extend([idx, int(row["tick"])])
    text = html([payload, market, PAIRS, seed_panel(stats)])
    out.mkdir()
    (out / "index.html").write_text(text)
    print("离线图廊", len(text.encode()), "字节")


if __name__ == "__main__":
    export(*map(Path, sys.argv[1:]))
