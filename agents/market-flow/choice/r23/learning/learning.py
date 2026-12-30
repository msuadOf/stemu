"""R23 机构等待学习。将 Y 的个人记忆与 O 的委托和成交两侧逐单核对。"""

import argparse
import csv
import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from r20.metrics.metrics import CODES, SEEDS, write  # noqa: E402

BASE = dict(
    DeepValue=13750, Defensive=11250, Balanced=8750, Growth=7750, ActiveTrader=6250
)
INITIAL = (0, 2500)


@dataclass(slots=True)
class Record:
    at: int
    stock: int
    owner: int
    side: str
    style: str
    samples: int
    score: int
    wait: int
    posted: int = 0
    immediate: int = 0
    delayed: int = 0
    last: int = 0
    serial: int | None = None
    result: tuple | None = None
    boundary: str = ""


def day(tick):
    return (tick - 1) // 255 + 1


def reconcile(lines, styles):
    records = {}
    for line in lines:
        if line.startswith("Y,"):
            _, action, at, stock, account, buy, *rest = line.strip().split(",")
            at, stock, account = map(int, (at, stock, account))
            side = {"1": "B", "0": "S"}[buy]
            if not 0 <= stock < len(CODES) or not 1 <= at <= 255 * 25:
                raise ValueError(f"记忆时点或股票错误 {line}")
            if action == "S":
                key = at, stock, account, side
                style = rest[0]
                samples, score, base, wait = map(int, rest[1:])
                if (
                    key in records
                    or not 16 <= (at - 1) % 255 + 1 <= 252
                    or samples < 0
                    or not 0 <= score <= 10000
                ):
                    raise ValueError(f"重复或无效申报 {line}")
                if (
                    style != styles.get(account)
                    or BASE.get(style) != base
                    or wait != base + score // 2
                ):
                    raise ValueError(f"风格、倍率与本人记忆不符 {line}")
                records[key] = Record(*key, style, samples, score, wait)
            elif action == "L":
                start, queued, left, count, score = map(int, rest)
                r = records.get((start, stock, account, side))
                if (
                    not r
                    or at <= start
                    or r.result is not None
                    or not 0 <= left <= queued
                    or not queued
                ):
                    raise ValueError(f"记忆反馈无对应排队子单或终结重复 {line}")
                r.result = (at, queued, left, count, score)
            else:
                raise ValueError(f"未知记忆事件 {line}")
        elif line.startswith("O,"):
            f = line.strip().split(",")
            d, t, stock, qty = map(int, (f[1], f[2], f[3], f[7]))
            at = (d - 1) * 255 + t
            if f[4] == "N":
                if f[5] == "P" and 16 <= t <= 252:
                    r = records.get((at, stock, int(f[8]), f[6]))
                    if not r or r.posted or qty <= 0:
                        raise ValueError(f"连续竞价受理与机构记忆不符 {line}")
                    r.posted = qty
                continue
            for i, side in enumerate(("B", "S")):
                if f[5 + i] != "P":
                    continue
                start = int(f[10 + i])
                if not 16 <= start <= 252:
                    continue
                serial = int(f[13 + i])
                r = records.get(((d - 1) * 255 + start, stock, int(f[8 + i]), side))
                if (
                    not r
                    or t < start
                    or qty <= 0
                    or f[8] == f[9]
                    or r.serial not in (None, serial)
                    or r.immediate + r.delayed + qty > r.posted
                    or (t > start and f[4] == side)
                ):
                    raise ValueError(f"计划成交时序、身份、数量或方向不符 {line}")
                r.serial = serial
                r.last = max(r.last, at)
                if t == start:
                    r.immediate += qty
                else:
                    r.delayed += qty
    if not records:
        raise ValueError("无可核对的 Y,S 提交")
    # Y,L 可能先于同拍 O 写入，等全部成交归属后再按原单顺序检查。
    history = {}
    for key, r in sorted(records.items()):
        identity = r.stock, r.owner, r.side
        last, count, score = history.get(identity, (0, *INITIAL))
        if last > r.at:
            raise ValueError(f"申报先于上一笔经验生效 {key}")
        if count and day(last) < day(r.at):
            r.boundary = "carried"
            if (r.samples, r.score) == INITIAL:
                r.boundary = "reset"
                count, score = INITIAL
        if (r.samples, r.score) != (count, score):
            raise ValueError(
                f"记忆未按账户、股、侧延续 {key} 预期 {count, score} 实际 {r.samples, r.score}"
            )
        end = r.at
        if r.result:
            end, queued, left, new_count, new_score = r.result
            if (
                queued != r.posted - r.immediate
                or left != queued - r.delayed
                or r.last > end
            ):
                raise ValueError(f"经验与真实成交不符 {r}")
            score = (3 * score + 10000 * r.delayed // queued) // 4
            count += 1
            if (count, score) != (new_count, new_score):
                raise ValueError(f"记忆更新错误 {r} 预期 {count, score}")
        history[identity] = end, count, score
    return list(records.values())


def collect(rows):
    counts = Counter()
    waits = Counter()
    peers = defaultdict(list)
    for r in rows:
        counts["submitted"] += 1
        counts["accepted"] += r.posted > 0
        counts["used"] += r.samples > 0
        counts["carried"] += r.boundary == "carried"
        counts["reset"] += r.boundary == "reset"
        counts["rested"] += r.posted > r.immediate
        if r.result:
            counts["learned"] += 1
            counts["queued"] += r.posted - r.immediate
            counts["delayed"] += r.delayed
            counts["empty"] += r.delayed == 0
            counts["full"] += r.result[2] == 0
        else:
            counts["unobserved_delayed"] += r.delayed
        waits[r.wait] += 1
        peers[r.at, r.stock, r.side, r.style].append(r)
    witness = []
    for (at, stock, side, style), group in peers.items():
        if len(group) < 2:
            continue
        counts["peers"] += 1
        ordered = sorted(group, key=lambda r: (r.wait, r.owner))
        lo, hi = ordered[0], ordered[-1]
        if lo.wait != hi.wait:
            counts["diverged"] += 1
            witness.append(
                dict(
                    day=day(at),
                    tick=(at - 1) % 255 + 1,
                    code=CODES[stock],
                    style=style,
                    side=side,
                    low_owner=lo.owner,
                    low_samples=lo.samples,
                    low_bp=lo.wait,
                    high_owner=hi.owner,
                    high_samples=hi.samples,
                    high_bp=hi.wait,
                    spread_bp=hi.wait - lo.wait,
                )
            )
    return counts, waits, max(witness, key=lambda r: r["spread_bp"], default=None)


def summary(counts, waits):
    fields = "submitted accepted used carried reset rested learned queued delayed empty full unobserved_delayed peers diverged".split()
    result = {k: counts[k] for k in fields}
    seen = 0
    for value, n in sorted(waits.items()):
        seen += n
        for p in (5, 50, 95):
            if seen * 100 >= counts["submitted"] * p:
                result.setdefault(f"wait_p{p:02}", value)
    return result


def describe(rows):
    return summary(*collect(rows)[:2])


def complete_log(lines):
    """五股每日应各有一条 A 行，拒绝截断的实验数据。"""
    days = defaultdict(set)
    for line in lines:
        if not line.startswith("A,"):
            yield line
            continue
        _, date, code, *_ = line.split(",")
        if code in days[date]:
            raise ValueError(f"股票日重复 {date} {code}")
        days[date].add(code)
    if len(days) != 25 or any(codes != set(CODES) for codes in days.values()):
        raise ValueError("需要 25 日、5 股的完整逐笔日志")


def scan(job):
    root, arm, seed = job
    path = root / f"arm-{arm}" / str(seed)
    styles = {}
    with path.with_suffix(".plans").open() as f:
        for r in csv.DictReader(f):
            if styles.setdefault(int(r["owner"]), r["style"]) != r["style"]:
                raise ValueError(f"机构风格漂移 {path} {r}")
    with path.with_suffix(".log").open() as f:
        try:
            rows = reconcile(complete_log(f), styles)
        except ValueError as exc:
            raise ValueError(f"{path} {exc}") from exc
    groups = defaultdict(list)
    for r in rows:
        groups[r.style, r.side].append(r)
    return {k: collect(v) for k, v in groups.items()}


def run(root, seeds):
    if not seeds or len(seeds) != len(set(seeds)):
        raise ValueError("需要不重复的种子")
    jobs = [(root, arm, seed) for arm in (17, 317) for seed in seeds]
    totals = defaultdict(lambda: (Counter(), Counter()))
    by_seed = []
    peers = []
    workers = min(24, len(jobs))
    print(f"机构成交学习 {len(jobs)} 局，{workers} 路", flush=True)
    with ProcessPoolExecutor(workers) as pool:
        for (_, arm, seed), groups in zip(jobs, pool.map(scan, jobs), strict=True):
            counts, waits = Counter(), Counter()
            for (style, side), (c, w, example) in sorted(groups.items()):
                counts.update(c)
                waits.update(w)
                for key in [(arm, style, side), (arm, "all", "all")]:
                    totals[key][0].update(c)
                    totals[key][1].update(w)
                if example:
                    peers.append(dict(arm=arm, seed=seed, **example))
            by_seed.append(dict(arm=arm, seed=seed, **summary(counts, waits)))
    out = root / "learning-results"
    out.mkdir()
    styles = []
    all_rows = []
    for (arm, style, side), (counts, waits) in sorted(totals.items()):
        row = dict(arm=arm, style=style, side=side, **summary(counts, waits))
        if style == "all":
            print(row)
            all_rows.append(row)
        else:
            styles.append(row)
    write(out / "summary.csv", all_rows)
    write(out / "styles.csv", styles)
    write(out / "seeds.csv", by_seed)
    if peers:
        write(out / "peers.csv", peers)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("root", type=Path)
    cli.add_argument("--seeds", type=int, nargs="+", default=SEEDS)
    args = cli.parse_args()
    run(args.root, args.seeds)
