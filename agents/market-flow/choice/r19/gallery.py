"""用 R17 的盘口与成交核算口径，联动比较三组真实行情。"""

import argparse
import csv
import json
import sys
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from statistics import median_low

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
# R17 的独立脚本按自身目录加载 shape。
sys.path.append(str(HERE.parent / "r17"))
from r17 import gallery as prior  # noqa: E402

NAMES = {"simple": "R17 Simple", "dual": "R19 双账户", "real": "Real"}
CODES = prior.CODES
ROLES = ("inst_buy", "inst_sell", "retail_buy", "retail_sell")
KEY = ["day", "date", "code", "tick"]


def active_row(tick, values, buy, sell):
    if (
        len(values) != 4
        or min(values) < 0
        or (not 16 <= tick <= 252 and any(values))
        or (values[0] + values[2], values[1] + values[3]) != (buy, sell)
    ):
        raise ValueError(f"第 {tick} 拍主动量与成交不符 {values} {buy} {sell}")
    return tuple(values)


def annotate(r, opening, sides, roles):
    if not r["low"] <= opening <= r["high"]:
        raise ValueError("开盘价超出日 K")
    if r["points"][0]["qty"] and r["points"][0]["last"] != opening:
        raise ValueError("开盘集合成交与日 K 开盘不符")
    valid = r["qty"] > 0
    r.update(
        open=opening,
        up=int(valid and r["close"] > r["prev"]),
        down=int(valid and r["close"] < r["prev"]),
        unchanged=int(valid and r["close"] == r["prev"]),
        at_upper=int(valid and r["high"] == r["upper"]),
        at_lower=int(valid and r["low"] == r["lower"]),
    )
    dual = r["mode"] in ("dual", "passive")
    if dual != (roles is not None):
        raise ValueError("仅双账户必须提供归因")
    r.update(
        {
            k: 0 if dual else None
            for k in (
                *ROLES,
                "inst_minutes",
                "retail_minutes",
                "inst_big",
                "inst_run",
                "inst_peak",
                "inst_sell_peak",
            )
        }
    )
    r.update(inst_tick=None, inst_sell_tick=None, run_tick=None)
    streak = 0
    for p in r["points"]:
        t = p["tick"]
        p["buy"], p["sell"] = sides[t]
        if not dual:
            continue
        a = active_row(t, roles[t], *sides[t])
        p["roles"] = a
        for key, qty in zip(ROLES, a, strict=True):
            r[key] += qty
        r["inst_minutes"] += bool(a[0] + a[1])
        r["retail_minutes"] += bool(a[2] + a[3])
        r["inst_big"] += int(a[0] + a[1] >= 2000)
        for value, key, at in [
            (a[0], "inst_peak", "inst_tick"),
            (a[1], "inst_sell_peak", "inst_sell_tick"),
        ]:
            if value > r[key]:
                r[key], r[at] = value, t
        if t == 136:
            streak = 0
        sign = (a[0] > a[1]) - (a[0] < a[1])
        streak = streak + sign if streak * sign > 0 else sign
        if abs(streak) > r["inst_run"]:
            r["inst_run"], r["run_tick"] = abs(streak), t


def extra(path, header, expected):
    values = {}
    with path.open() as f:
        reader = csv.reader(f)
        if next(reader, None) != header:
            raise ValueError(f"列名不符 {path}")
        for row in reader:
            if len(row) != len(header):
                raise ValueError(f"列数不符 {path}")
            k = (int(row[0]), row[1], row[2])
            if header[3] == "tick":
                k += (int(row[3]),)
            if k in values:
                raise ValueError(f"重复行 {path} {k}")
            values[k] = row
    if set(values) != expected:
        raise ValueError(f"股票日或时点缺失、错位 {path}")
    return values


def read(job):
    folder, mode, seed, days = job
    path = folder / mode / str(seed)
    rows = prior.read(job)
    keys = {(r["day"], r["date"], r["code"]) for r in rows}
    ticks = {(*k, t) for k in keys for t in range(1, 256)}
    daily = extra(path.with_suffix(".open"), KEY[:3] + ["open"], keys)
    minutes = extra(path.with_suffix(".minute"), prior.MINUTE, ticks)
    active = (
        extra(path.with_suffix(".active"), KEY + list(ROLES), ticks)
        if mode in ("dual", "passive")
        else None
    )
    for r in rows:
        k = (r["day"], r["date"], r["code"])
        sides = {t: tuple(map(int, minutes[*k, t][-2:])) for t in range(1, 256)}
        roles = (
            None
            if active is None
            else {
                t: active_row(t, list(map(int, active[*k, t][4:])), *sides[t])
                for t in range(1, 256)
            }
        )
        annotate(r, int(daily[k][3]), sides, roles)
    return rows


def pair(rows):
    groups = defaultdict(dict)
    for r in rows:
        m = r["mode"]
        key = r["seed"], r["day"], r["code"]
        if m in groups[key] or m == "dual" and r["own"]:
            raise ValueError(f"重复或双账户自成交 {key} {m}")
        groups[key][m] = r
    for k, data in groups.items():
        if (
            data.keys() != NAMES.keys()
            or len({r["date"] for r in data.values()}) != 1
            or (k[1] == 1 and len({r["prev"] for r in data.values()}) != 1)
        ):
            raise ValueError(f"三组观测不齐或起点不一致 {k}")
        for m, r in data.items():
            if k[1] > 1 and (k[0], k[1] - 1, k[2]) in groups:
                previous = groups[k[0], k[1] - 1, k[2]][m]
                if r["prev"] != (
                    previous["close"] if previous["qty"] else previous["prev"]
                ):
                    raise ValueError(f"跨日昨收错位 {k} {m}")
    return groups


def sample(rows):
    groups = pair(rows)
    keys = sorted(groups)
    selected = defaultdict(list)
    selected[keys[0][0], 1, "600610"].append("固定首日")
    for c in CODES:
        group = [k for k in keys if k[2] == c]
        target = median_low(groups[k]["dual"]["active"] for k in group)
        selected[
            next(k for k in group if groups[k]["dual"]["active"] == target)
        ].append("双账户中位活跃")
    for m, name in NAMES.items():
        for field, label in (
            ("silent", "最长无量"),
            ("flat", "最长同价"),
            ("amplitude_bp", "振幅最大"),
            ("liquid_zig", "一分反转最多"),
        ):
            k = max(keys, key=lambda i: groups[i][m][field])
            if groups[k][m][field]:
                selected[k].append(name + " " + label)
    for field, label in (
        ("inst_peak", "机构主动买峰值"),
        ("inst_sell_peak", "机构主动卖峰值"),
        ("inst_run", "机构连续同向最长"),
    ):
        k = max(keys, key=lambda i: groups[i]["dual"][field])
        if groups[k]["dual"][field]:
            selected[k].append(label)
    for op, label in ((min, "五档连续增量最少"), (max, "五档连续增量最多")):
        k = op(
            keys,
            key=lambda i: groups[i]["dual"]["ladder5"] - groups[i]["simple"]["ladder5"],
        )
        selected[k].append(label)
    return [
        dict(label="、".join(labels), seed=k[0], day=k[1], code=k[2], pair=groups[k])
        for k, labels in selected.items()
    ]


def summary(group):
    if len({r["mode"] for r in group}) != 1:
        raise ValueError("必须按模式分别汇总")
    out = prior.summary(group)
    for key in (
        "up",
        "down",
        "unchanged",
        "at_upper",
        "at_lower",
        "buy",
        "sell",
        "active",
        *ROLES,
        "inst_big",
        "inst_minutes",
        "retail_minutes",
    ):
        out[key] = sum(r[key] for r in group) if group[0][key] is not None else None
    for key in ("inst_peak", "inst_sell_peak", "inst_run"):
        out[key] = max(r[key] for r in group) if group[0][key] is not None else None
    return out


def main(root, seeds, days):
    jobs = [(root, mode, s, days) for mode in NAMES for s in seeds]
    workers = min(24, len(jobs))
    print(f"分时和盘口核对 {workers} 路，共 {len(jobs)} 局", flush=True)
    with ProcessPoolExecutor(workers) as pool:
        rows = [r for batch in pool.map(read, jobs) for r in batch]
    selection = sample(rows)
    out = root / "charts"
    out.mkdir(exist_ok=True)
    prior.write(
        out / "daily.csv",
        [{k: v for k, v in r.items() if k not in ("points", "gaps")} for r in rows],
    )
    prior.write(
        out / "samples.csv",
        [{k: v for k, v in s.items() if k != "pair"} for s in selection],
    )
    table = []
    seeded = []
    for mode in NAMES:
        m = [r for r in rows if r["mode"] == mode]
        for code in ("all", *CODES):
            group = m if code == "all" else [r for r in m if r["code"] == code]
            record = dict(mode=mode, code=code, **summary(group))
            table.append(record)
            for s in seeds:
                seeded.append(
                    dict(
                        mode=mode,
                        code=code,
                        seed=s,
                        **summary([r for r in group if r["seed"] == s]),
                    )
                )
            if code == "all":
                print(
                    mode,
                    {
                        k: record[k]
                        for k in (
                            "days",
                            "full5_pct",
                            "ladder5_pct",
                            "inner_coverage_pct",
                            "zero_pct",
                            "own",
                        )
                    },
                )
    prior.write(out / "summary.csv", table)
    prior.write(out / "seeds.csv", seeded)
    histories = defaultdict(list)
    for r in rows:
        histories[r["mode"], r["seed"], r["code"]].append(
            [r[k] for k in ("date", "open", "high", "low", "close", "qty")]
        )
    for s in selection:
        for r in s["pair"].values():
            del r["gaps"]
            r["candles"] = histories[r["mode"], r["seed"], r["code"]]
    data = json.dumps(
        selection, ensure_ascii=False, allow_nan=False, separators=(",", ":")
    ).replace("<", r"\u003c")
    source = Path(__file__).with_name("gallery.html").read_text()
    if source.count("<!--SAMPLES-->") != 1:
        raise ValueError("模板缺少唯一入口")
    (out / "index.html").write_text(source.replace("<!--SAMPLES-->", data))
    print(len(selection), "组配对样本", out / "index.html")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path)
    p.add_argument(
        "--seeds", type=lambda s: tuple(map(int, s.split(","))), default=prior.SEEDS
    )
    p.add_argument("--days", type=int, default=5)
    args = p.parse_args()
    if len(set(args.seeds)) != len(args.seeds) or args.days < 1:
        p.error("种子重复或日数无效")
    main(args.root, args.seeds, args.days)
