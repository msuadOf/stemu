"""对 R28 高价种子 2001 做逐户 T+1 归因，并检查风险是否转移到其他证券或时间。"""

import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r27.long import stress  # noqa: E402
from tail.tail import CODES  # noqa: E402

VERSIONS = ("current", "opening", "a", "b")
WINDOWS = ((1, 25), (26, 40), (1, 40))
SUMS = (*stress.MEASURES, "P_buy", "P_sell", "T_sell", "position_pnl")


def sell_legs(lines):
    """O 的受理行不产生交割。仅对已经由 accounts 核实的成交拆分卖方动机。"""
    result = defaultdict(Counter)
    for line in lines:
        if not line.startswith("O,"):
            continue
        v = line.split(",")
        if v[4] != "N" and v[6] in ("P", "T"):
            result[int(v[1]), int(v[9]), int(v[3])][v[6] + "_sell"] += int(v[7])
    return result


def mark(held, prev, close, flow, legs):
    if not 0 <= flow["sell"] <= held:
        raise ValueError("卖出超过隔夜持仓")
    if legs["T_sell"] + legs["P_sell"] != flow["sell"]:
        raise ValueError("卖腿与交割不符")
    # 每日以前收重估旧仓，另计当日真实买卖含费现金流与收盘市值。
    pnl = held * (close - prev)
    pnl += flow["buy"] * close - flow["cost"]
    pnl += flow["net"] - flow["sell"] * close
    return held + flow["buy"] - flow["sell"], pnl


def path(bars, start, end):
    if not 1 <= start <= end <= len(bars):
        raise ValueError("日线窗口越界")
    for i in range(max(1, start - 1), end):
        if bars[i][0] != bars[i - 1][1]:
            raise ValueError(f"第 {i + 1} 日前收与上日收盘不符")
    closes = [close for prev, close in bars[start - 1 : end]]
    return dict(close=closes[-1], **stress.price_path(bars[start - 1][0], closes))


def holdings(lines, ledger, verify):
    initial = {}
    direct = {}
    for line in lines:
        if line.startswith("J27,"):
            owner, i, qty = map(int, line.strip().split(",")[1:])
            if (owner, i) in direct or qty < 0:
                raise ValueError(f"开局记录异常 {line}")
            direct[owner, i] = qty
        if line.startswith("I,1,"):
            v = line.split(",")
            if v[4] != "Inst":
                continue
            owner, i, qty = map(int, (v[5], v[3], v[8]))
            flow = ledger[1, owner, i]
            if (owner, i) in initial or CODES[i] != v[2] or qty < flow["buy"]:
                raise ValueError(f"首日名册异常 {line}")
            initial[owner, i] = qty - flow["buy"] + flow["sell"]
    if initial.keys() != {(o, i) for o in stress.OWNERS for i in range(len(CODES))}:
        raise ValueError("开局名册缺失或错位")
    if (verify or direct) and initial != direct:
        raise ValueError("开局持股与交割反推值不符")
    return initial


def verify_plans(initial, lines, rows):
    """同拍成交先记入持仓，随后比对 Trace 输出的计划持股快照。"""
    changes = defaultdict(Counter)
    for line in lines:
        if not line.startswith("O,"):
            continue
        v = line.split(",")
        if v[4] == "N":
            continue
        d, t, i, q = map(int, (v[1], v[2], v[3], v[7]))
        for owner, delta in ((int(v[8]), q), (int(v[9]), -q)):
            if owner in stress.OWNERS:
                changes[d, t][owner, i] += delta
    held = initial.copy()
    events = iter(sorted(changes.items()))
    event = next(events, None)
    checked, prev = 0, (0, 0)
    for row in rows:
        dt = int(row["day"]), int(row["tick"])
        if dt < prev:
            raise ValueError("计划日志顺序错误")
        prev = dt
        while event and event[0] <= dt:
            for key, delta in event[1].items():
                held[key] += delta
            event = next(events, None)
        key = int(row["owner"]), int(row["stock"])
        if held[key] != int(row["held"]):
            raise ValueError(f"计划持仓异常 {dt} {key} {held[key]} {row}")
        checked += 1
    if not checked:
        raise ValueError("缺少计划持仓")
    return checked


def overnight(segments):
    # 每个证券都剔除窗口末日买入。旧批次的卖出优先级从首日延续，不在分窗时重置。
    total = stress.audit.aggregate(r for segment in segments for r in segment[:-1])
    if not 0 <= total["next_sold"] <= total["max_next"] <= total["eligible"]:
        raise ValueError("次日退出超过可归属股数")
    x = stress.audit.summarize(total)
    return dict(
        **{
            k: x[k]
            for k in (
                "eligible",
                "next_sold",
                "sold_pct",
                "sold_pnl",
                "open_pnl",
                "total_pnl",
                "total_bp",
            )
        },
        max_next=total["max_next"],
        unexited=x["eligible"] - x["next_sold"],
    )


def windows(books, bars):
    rows = []
    for start, end in WINDOWS:
        values = []
        segments = []
        for code in CODES:
            segment = [books[code, d] for d in range(start, end + 1)]
            segments.append(segment)
            x = stress.audit.aggregate(segment)
            totals = {k: x[k] for k in SUMS}
            prices = path(bars[code], start, end)
            touches = [d for d in range(start, end + 1) if books[code, d]["touch"]]
            rows.append(
                dict(
                    start=start,
                    end=end,
                    code=code,
                    **prices,
                    **totals,
                    **overnight([segment]),
                    first_touch=touches[0] if touches else None,
                )
            )
            values.append(totals)
        total = stress.audit.aggregate(values)
        rows.append(
            dict(
                start=start,
                end=end,
                code="all",
                **dict.fromkeys(prices),
                **total,
                **overnight(segments),
                first_touch=None,
            )
        )
    return rows


def scan(stem):
    dates, owners, markets, daily = stress.scan(stem)
    _, books, ledger = stress.read_days(stem, 40)
    with stem.with_suffix(".log").open() as f:
        initial = holdings(f, ledger, stem.parent.name != "current")
        f.seek(0)
        sellers = sell_legs(f)
        f.seek(0)
        with stem.with_suffix(".plans").open() as plans:
            checked = verify_plans(initial, f, csv.DictReader(plans))
            print(f"{stem.parent.name} 核验 {checked} 行计划持仓", flush=True)
    with stem.with_suffix(".csv").open() as f:
        by_date = {
            (r["code"], r["date"]): (int(r["prev"]), int(r["close"]))
            for r in csv.DictReader(f)
        }
    bars = {c: [by_date[c, date] for date in dates] for c in CODES}
    if bars["600610"][0][0] != 20000:
        raise ValueError("高价组开局价格不符")
    reference = {r["owner"]: r for r in owners}
    flows = []
    for i, code in enumerate(CODES):
        closes = [close for _, close in bars[code]]
        for owner in stress.OWNERS:
            history = [ledger[d, owner, i] for d in range(1, 41)]
            for d, lot in enumerate(stress.audit.cohort(history, closes), 1):
                books[code, d].update(lot)
            held = initial[owner, i]
            tail = Counter()
            for d, (prev, close) in enumerate(bars[code], 1):
                flow = ledger[d, owner, i]
                legs = sellers[d, owner, i]
                held, pnl = mark(held, prev, close, flow, legs)
                x = dict(
                    P_buy=flow["P"],
                    T_sell=legs["T_sell"],
                    P_sell=legs["P_sell"],
                    position_pnl=pnl,
                )
                books[code, d].update(x)
                if d >= 26:
                    tail.update(**x, T_buy=flow["T"])
                if i == 0 and d in (25, 40) and held != reference[owner][f"holding{d}"]:
                    raise ValueError(f"持仓复核不符 {owner} {d}")
            if i == 0:
                r = reference[owner]
                if (
                    tail["position_pnl"] != r["position_pnl"]
                    or tail["T_buy"] + tail["P_buy"] != r["bought_through40"]
                    or tail["T_sell"] + tail["P_sell"] != r["all_sales"]
                ):
                    raise ValueError(f"逐户损益或交割不符 {owner}")
                flows.append(
                    dict(
                        owner=owner,
                        **tail,
                        T_net=tail["T_buy"] - tail["T_sell"],
                        P_net=tail["P_buy"] - tail["P_sell"],
                    )
                )
    return dates, initial, owners, markets, daily, windows(books, bars), flows


def run(root, out, versions=VERSIONS):
    if out.exists():
        raise FileExistsError(out)
    print(f"高价 2001，40 日，{len(versions)} 路", flush=True)
    tables = {
        name: [] for name in ("owners", "markets", "days", "stock_windows", "legs")
    }
    baseline = None
    with ProcessPoolExecutor(len(versions)) as pool:
        runs = pool.map(scan, (root / v / "2001" for v in versions))
        for version, (dates, initial, *sections) in zip(versions, runs, strict=True):
            if baseline is not None and baseline != (dates, initial):
                raise ValueError(f"日历或逐户开局不符 {version}")
            baseline = dates, initial
            for table, rows in zip(tables.values(), sections, strict=True):
                table.extend(dict(version=version, **r) for r in rows)
    out.mkdir()
    for name, rows in tables.items():
        stress.write(out / f"{name}.csv", rows)
        print(f"{name} 核验 {len(rows)} 行")


if __name__ == "__main__":
    run(Path(sys.argv[1]), Path(sys.argv[2]))
