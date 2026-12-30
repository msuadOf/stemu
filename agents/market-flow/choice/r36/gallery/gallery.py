"""按配对实验逐单重建散户申报、首次成交及买转卖事件。"""

import base64
import csv
import gzip
import json
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r31.retail.retail import check, parse, day, stamp, SEEDS, CODES  # noqa: E402
from r35.gallery.gallery import cards, frame, join, reconcile, TICKS  # noqa: E402
from r35.zeros.silence import order_role  # noqa: E402

PAIRS = {
    "flip_open": ("wide10", "散户复核 · 笼子关闭"),
    "wait_open": ("wide10", "散户等待 · 笼子关闭"),
    "flip_test": ("cage_wide10", "散户复核"),
    "wait_adapt": ("cage_wide10", "散户等待"),
    "wait_budget": ("cage_wide10", "等待与让价预算"),
    "t_adapt": ("cage_wide10", "机构做 T"),
    "hot_test": ("cage_wide10", "游资退出"),
    "hot_base": ("base", "原版游资复核"),
    "combined": ("cage_wide10", "组合实验"),
    "cage_wide10": ("base", "R35 对照"),
}
FOCUS = [316, 2004, 14, "600101"]


def observed(lines, d, stock):
    """新报按下单拍计，累计实成含收盘，成交率只数至少部分成交的不同委托。"""
    orders = {}
    filled = Counter()
    instant = set()
    actual = defaultdict(list)
    public = Counter()
    legs = []
    for line in lines:
        if line.startswith(f"F31,{d},"):
            _, _, raw_t, payload = line.split(",", 3)
            if '"Submitted":' not in payload:
                continue
            x = json.loads(payload)["Submitted"]
            if x["code"] != stock:
                continue
            tick, oid, owner, q = (
                int(raw_t),
                x["order"],
                int(x["account"]),
                int(x["qty"]),
            )
            side = {"Buy": "B", "Sell": "S"}[x["side"]]
            role = order_role(owner, x["plan"])
            check(oid not in orders and q > 0 and 1 <= tick <= 255, line)
            orders[oid] = tick, owner, role, side, q
            public[orders[oid]] += 1
        elif line.startswith(f"O,{d},"):
            r = line.strip().split(",")
            if int(r[3]) != stock:
                continue
            t, q = int(r[2]), int(r[7])
            if r[4] == "N":
                public[t, int(r[8]), r[5], r[6], q] -= 1
            else:
                for j, side in enumerate("BS"):
                    legs.append(
                        (
                            int(r[13 + j]),
                            t,
                            int(r[10 + j]),
                            int(r[8 + j]),
                            r[5 + j],
                            side,
                            q,
                        )
                    )
    check(not any(public.values()), "申报流水与公开记录不符", d, stock)
    for oid, t, start, owner, role, side, q in legs:
        tick, who, kind, direction, size = orders[oid]
        check(
            (tick, who, kind, direction) == (start, owner, role, side)
            and tick <= t
            and q > 0,
            oid,
            t,
        )
        if tick == t:
            instant.add(oid)
        filled[oid] += q
        check(filled[oid] <= size, oid, size, filled[oid])
    new = {t: [0] * 4 for t in TICKS}
    b = s = tr = nr = hit = rb = direct = 0
    for oid, (t, owner, role, side, q) in orders.items():
        if not 16 <= t <= 252:
            continue
        b += side == "B"
        s += side == "S"
        tr += role == "T" and side == "B"
        new[t][int(side == "S")] += 1
        if role == "R":
            actual[t, owner].append((q, side))
            nr += 1
            hit += filled[oid] > 0
            direct += oid in instant
            rb += side == "B"
            new[t][2] += 1
            new[t][3] += oid in instant
    return dict(
        sides=[b, s, tr],
        retail=[nr, hit, direct],
        retail_buys=rb,
        new=list(new.values()),
    ), actual


def review(lines, d, stock, actual):
    out = []
    for line in lines:
        if not line.startswith("R31,"):
            continue
        r = parse(line)
        t = stamp(r.tick)
        if (
            day(r.tick) != d
            or not 16 <= t <= 252
            or r.orig != stock
            or r.code != stock
            or r.delta <= 0
        ):
            continue
        sent = actual.get((t, r.owner), [])
        check(
            r.initial == "Add"
            and r.reason == "PersonalAnalysis"
            and r.want < 0
            and r.action == "Reduce"
            and int(r.score) < 0
            and r.held > 0,
            r,
        )
        check(len(sent) == r.intents and all(side == "S" for q, side in sent), r, sent)
        status = (
            "新报"
            if sent
            else "撤旧单"
            if r.cancel
            else "保留旧单"
            if r.pending
            else "未提交"
        )
        out.append(
            [
                t,
                r.owner,
                r.motive,
                r.delta,
                int(r.score),
                r.want,
                sum(q for q, side in sent),
                status,
                r.held,
                r.style,
            ]
        )
    return sorted(out)


def verify_case(rows, ref):
    refs = {(int(r["tick"]), int(r["owner"])): r for r in ref}
    check(
        len(refs) == len(ref) == len(rows) == len({(r[0], r[1]) for r in rows}),
        "买入复核样本重复或缺行",
    )
    out = []
    for row in rows:
        key = row[0], row[1]
        check(key in refs and int(refs[key]["score"]) == row[4], key)
        r = refs[key]
        remainder = int(r["without_driver"]) if r["without_driver"] != "" else None
        check(
            (r["initial"], int(r["add"]), -int(r["reduce"]), int(r["held"]))
            == (row[2], row[3], row[5], row[8]),
            key,
        )
        check(int(r["supported"]) == int(remainder is not None and remainder < 0), key)
        out.append([*row, remainder, r["driver"]])
    return out


def feedback(lines, d, stock, actual):
    """W36 是散户复核记录，T36 仅代表机构有意调整候选价。"""
    changes = defaultdict(list)
    for line in lines:
        kind, t, x, y, tag, *rest = line.strip().split(",")
        owner, i = (int(x), int(y)) if kind == "W36" else (int(y), int(x))
        t = int(t)
        if day(t) != d or i != stock:
            continue
        tick = stamp(t)
        check(16 <= tick <= 252, line)
        row = [tag, owner]
        if kind == "W36":
            age, behind, spread, since = map(int, rest[:4])
            cancel, n = map(int, rest[5:])
            check(
                1 <= owner <= 500
                and 0 <= float(rest[4]) <= 1
                and cancel in (0, 1)
                and n == len(actual.get((tick, owner), [])),
                line,
            )
            if tag == "drop":
                check(cancel and not n, line)
            elif tag == "review":
                check(
                    age > 0 and behind >= 0 and spread > 0 and since >= -1 and not n,
                    line,
                )
                row.extend([age, behind, spread, since, cancel])
            elif tag == "recall":
                check(not cancel, line)
                row.append(n)
            else:
                raise ValueError(line)
        else:
            accepted, left, old, new, bid, ask, fair, risk, aligned = map(int, rest)
            check(
                kind == "T36"
                and 501 <= owner <= 525
                and 0 < accepted < t
                and left > 0
                and 0 < bid < ask
                and risk > 0
                and aligned in (0, 1),
                line,
            )
            check(
                (tag == "Buy" and 0 < old < new <= fair < ask)
                or (tag == "Sell" and bid < fair <= new < old),
                line,
            )
            row.extend([t - accepted, old, new])
        changes[tick].append(row)
    return dict(changes)


def load(job):
    root, v, a, s, d, c = job
    _, charts = cards.read((root / v, a, s, 25))
    focus = [a, s, d, c] == FOCUS and v == "wide10"
    events = []
    observations = []
    changes = []
    start = (d - 1) * 255
    with (root / v / f"arm-{a}/{s}.log").open("rb") as f:
        keys = (f"F31,{d},".encode(), f"O,{d},".encode())
        for line in f:
            if line.startswith(keys):
                events.append(line.decode())
            elif line.startswith((b"W36,", b"T36,")):
                if start < int(line.split(b",", 2)[1]) <= start + 255:
                    changes.append(line.decode())
            elif (
                focus
                and line.startswith(b"R31,")
                and start < int(line.split(b",", 2)[1]) <= start + 255
            ):
                observations.append(line.decode())
    idx = CODES.index(c)
    record = frame(charts[s, d, c], events, d, idx)
    fields, actual = observed(events, d, idx)
    record.update(fields)
    record["changes"] = feedback(changes, d, idx, actual)
    if focus:
        rows = review(observations, d, idx, actual)
        check(
            len(rows) == 21
            and record["sides"] == [197, 315, 197]
            and record["qty"] == 0
            and record["retail"] == [23, 0, 0],
            fields["sides"],
            rows,
        )
        check(all(p[3] and p[4] for p in record["pts"][1:-1]), "双边报价缺拍")
        record["reviews"] = rows
    return record


def read_summary(root, versions):
    result = {}
    fill = {}
    with (root / "fill/market.csv").open() as f:
        for r in csv.DictReader(f):
            if r["version"] not in versions:
                continue
            key = int(r["arm"]), r["version"]
            check(key not in fill, "重复散户样本", key)
            rates = []
            for prefix in ("retail", "retail_zero"):
                orders, n = int(r[prefix + "_orders"]), int(r[prefix + "_filled"])
                ratio = float(r[prefix + "_pct"])
                check(
                    0 <= n <= orders
                    and orders > 0
                    and ratio == round(100 * n / orders, 4),
                    r,
                )
                rates.append(ratio)
            fill[key] = rates
    with (root / "final/market.csv").open() as f:
        for r in csv.DictReader(f):
            if r["version"] not in versions:
                continue
            key = int(r["arm"]), r["version"]
            check(
                key not in result
                and key in fill
                and int(r["days"]) == 875
                and int(r["minutes"]) == 207375,
                r,
            )
            result[key] = [
                float(r["zero_pct"]),
                int(r["two"]),
                *fill[key],
                int(r["missing_bid"]),
                int(r["frozen60"]),
                int(r["no_trade"]),
                float(r["day_all_p50"]),
                float(r["minute_p90"]),
                float(r["spread_p50"]),
                int(r["jump100"]),
            ]
    keys = [(a, v) for a in (16, 316) for v in versions]
    check(set(keys) == set(result) == set(fill), "汇总不全")
    return [[*key, *result[key]] for key in keys]


def encode(data):
    raw = json.dumps(
        data, ensure_ascii=False, allow_nan=False, separators=(",", ":")
    ).encode()
    return base64.b64encode(gzip.compress(raw, compresslevel=6, mtime=0)).decode()


def html(data):
    template = Path(__file__).with_name("gallery.html").read_text()
    check(template.count("__DATA__") == 1, "图廊模板数据入口不唯一")
    text = template.replace("__DATA__", encode(data))
    check(len(text.encode()) < 1_000_000, "图廊超过体积限制", len(text.encode()))
    return text


def require_cases(cases):
    check(
        cases[0][:4] == FOCUS and len({tuple(r[:4]) for r in cases}) == len(cases),
        "首例错误或重复",
    )
    check(
        {r[0] for r in cases} == {16, 316} and {r[1] for r in cases} == set(SEEDS),
        "双价或种子不全",
    )
    for a, s, d, c, title, t, v in cases:
        check(
            c in CODES and 1 <= d <= 25 and title and t in TICKS and v in PAIRS, a, s, c
        )


def export(root, out, detail, cases):
    require_cases(cases)
    versions = list(dict.fromkeys(["base", "wide10", "cage_wide10", *PAIRS]))
    summary = read_summary(root, versions)
    with detail.open() as f:
        ref = list(csv.DictReader(f))
    jobs = [(root, v, *case[:4]) for case in cases for v in versions]
    print(f"{len(jobs)} 条日内路径，16 路核对申报及实成", flush=True)
    with ProcessPoolExecutor(16) as pool:
        records = list(pool.map(load, jobs))
    days = {}
    with (root / "final/daily.csv").open() as f:
        for r in csv.DictReader(f):
            k = r["version"], int(r["arm"]), int(r["seed"]), int(r["day"]), r["code"]
            check(k not in days, k)
            days[k] = r
    payload = []
    n = len(versions)
    for i, case in enumerate(cases):
        group = dict(
            zip(versions, join(records[n * i : n * i + n], case[2], n), strict=True)
        )
        for v, r in group.items():
            reconcile(r, days[v, *case[:4]])
        if i == 0:
            rows = verify_case(group["wide10"].pop("reviews"), ref)
        payload.append([case, group])
        print(
            case,
            [(v, r["active"], r["retail"], r["daily"]) for v, r in group.items()],
            flush=True,
        )
    text = html([payload, summary, rows, PAIRS])
    out.mkdir()
    (out / "index.html").write_text(text)
    print(f"离线图廊 {len(text.encode())} 字节")


if __name__ == "__main__":
    samples = json.loads(Path(__file__).with_name("cases.json").read_text())
    export(*map(Path, sys.argv[1:]), samples)
