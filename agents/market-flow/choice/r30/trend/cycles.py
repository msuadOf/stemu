"""按成交腿、首日持仓和日终交割复原每一段空仓，并检验真实方向评分。"""

import csv
import sys
from pathlib import Path
from collections import Counter, defaultdict
from dataclasses import dataclass
from functools import lru_cache
from concurrent.futures import ProcessPoolExecutor
from roster import expected, write, SEEDS, OWNERS, STYLES, MODES
from contrast import pair
from full import step_status

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r29/plans"))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r29"))
from upstream import check_replay
from detail import trend
from flow import CODES, unique, reason, parse_score


@dataclass
class Episode:
    exit_tick: int
    entry_tick: int = 0
    order_tick: int = 0
    motive: str = ""
    sent: int = 0
    first_sent: int = 0
    observations: int = 0
    strong: int = 0
    upstream: int = 0
    pending: int = 0
    paused: int = 0
    plan: int = 0


class Book:
    def __init__(self, close, buy, sell):
        if min(close, buy, sell) < 0 or close < buy:
            raise ValueError("首日持仓与 T+1 不符")
        self.held = close - buy + sell
        self.sellable = self.held
        self.latest = 0
        self.rows = []

    def apply(self, tick, buy, sell, first):
        if tick <= self.latest or min(buy, sell) < 0:
            raise ValueError("重复、逆序或负数成交")
        if (tick - 1) // 255 != (self.latest - 1) // 255:
            self.sellable = self.held
        if (buy > 0) != (first is not None) or sell > self.sellable:
            raise ValueError("买入来源缺失或卖出超过可用")
        if not self.held and buy and self.rows:
            row = self.rows[-1]
            row.entry_tick = tick
            row.order_tick, row.motive = first
            if row.motive not in ("P", "T") or not 0 < row.order_tick <= tick:
                raise ValueError(row)
        self.held += buy - sell
        self.latest = tick
        self.sellable -= sell
        if sell and not self.held:
            self.rows.append(Episode(tick))


def summarize(rows):
    n = sum(bool(e.entry_tick) for e in rows)
    return dict(
        exits=len(rows),
        reentered=n,
        unfilled=len(rows) - n,
        previous=sum(0 < e.order_tick <= e.exit_tick for e in rows),
        new_plan_order=sum(
            e.order_tick > e.exit_tick and e.motive == "P" for e in rows
        ),
        new_t_order=sum(e.order_tick > e.exit_tick and e.motive == "T" for e in rows),
        sent_after=sum(bool(e.sent) for e in rows),
        sent_count=sum(e.sent for e in rows),
        after_day=sum(
            e.entry_tick and (e.entry_tick - 1) // 255 > (e.exit_tick - 1) // 255
            for e in rows
        ),
        full_day=sum((e.exit_tick - 1) // 255 < 24 for e in rows),
        next_day=sum(
            0 < e.entry_tick
            and (e.exit_tick - 1) // 255 < 24
            and (e.entry_tick - 1) // 255 <= (e.exit_tick - 1) // 255 + 1
            for e in rows
        ),
    )


@lru_cache(maxsize=None)
def preference(seed, owner, split):
    return bool(expected(seed, owner, split)["reverse"])


def checked_trend(seed, owner, split, short, long, actual):
    reverse = preference(seed, owner, split)
    calculated = trend(short, -long if reverse and long is not None else long)
    if actual != calculated:
        raise ValueError(
            f"趋势分量复算不符 {seed} {owner} {short} {long} {actual} {calculated}"
        )
    return reverse


def placebo(version, seed):
    return pair(seed, "base", version)


def net_exit(invested, buy, sell, fees):
    if min(invested, buy, sell, fees) < 0:
        raise ValueError("持仓及交割各项须非负")
    return sell - invested - buy - fees


def number(x):
    return int(x) if x else None


@dataclass
class Step:
    buy: int = 0
    sell: int = 0
    first: tuple | None = None
    p: int = 0
    t: int = 0
    observe: tuple | None = None


def parse(path, seed, version, detail):
    steps = defaultdict(lambda: defaultdict(Step))
    holding = {}
    legs = Counter()
    actual = {}
    orders = Counter()
    quotes = {}
    factors = {}
    legacy = {}
    checked = 0
    with path.open() as f:
        for line in f:
            if not line.startswith(
                ("I,", "O,", "L,", "P29,", "Q29,", "B30D,", "D29,", "G29,")
            ):
                continue
            x = line.rstrip().split(",")
            if x[0] == "I":
                _, day, code, i, kind, o, _, _, q, *_ = x
                if day != "1" or code != CODES[int(i)] or kind != "Inst":
                    raise ValueError(line)
                unique(holding, (int(o), int(i)), int(q))
            elif x[0] == "L":
                _, d, o, i, sell, q, gross, _ = x
                unique(
                    actual, (int(d), int(o), int(i), int(sell)), (int(q), int(gross))
                )
            elif x[0] == "O":
                d, t, i = map(int, x[1:4])
                tick = (d - 1) * 255 + t
                q = int(x[7])
                if q <= 0 or not (1 <= d <= 25 and 1 <= t <= 255 and 0 <= i < 5):
                    raise ValueError(line)
                if x[4] == "N":
                    o = int(x[8])
                    if o in OWNERS and x[6] == "B":
                        if x[5] not in ("P", "T"):
                            raise ValueError(line)
                        step = steps[o, i][tick]
                        step.p += int(x[5] == "P")
                        step.t += int(x[5] == "T")
                        orders[o, i, tick, x[5]] += q
                    continue
                buy, sell, submitted, _, price = map(int, x[8:13])
                if buy in OWNERS:
                    source = (d - 1) * 255 + submitted
                    key = buy, i, source, x[5]
                    orders[key] -= q
                    if orders[key] < 0 or source > tick:
                        raise ValueError(f"买入实成与委托不符 {line}")
                    step = steps[buy, i][tick]
                    step.buy += q
                    if step.first is None:
                        step.first = source, x[5]
                if sell in OWNERS:
                    steps[sell, i][tick].sell += q
                for side, owner in enumerate((buy, sell)):
                    if owner in OWNERS:
                        legs[d, owner, i, side, 0] += q
                        legs[d, owner, i, side, 1] += q * price
            elif detail:
                tick, i, o = map(int, x[1:4])
                if not 16 <= (tick - 1) % 255 + 1 <= 252:
                    continue
                key = o, i, tick
                if x[0] == "P29":
                    if x[4] != STYLES[(o - 501) % 5]:
                        raise ValueError(line)
                    step = steps[o, i][tick]
                    if step.observe is not None:
                        raise ValueError(key)
                    step.observe = tuple(x[5:])
                elif x[0] == "Q29":
                    unique(quotes, key, x[4])
                elif x[0] == "B30D":
                    short, long, part, cost, account, risk, adverse = map(number, x[4:])
                    checked_trend(
                        seed,
                        o,
                        0 if version == "stress" else MODES[version],
                        short,
                        long,
                        part,
                    )
                    unique(factors, key, (cost, account, risk, adverse))
                    checked += 1
                elif x[0] == "D29" and version == "stress":
                    unique(factors, key, (number(x[8]), None, None, None))
                    short, long = legacy.pop(key)
                    checked_trend(seed, o, False, short, long, number(x[5]))
                    checked += 1
                elif x[0] == "G29" and version == "stress":
                    unique(legacy, key, tuple(map(number, x[4:6])))
    both = {k[:4] for k in legs}
    if both != set(actual) or any(
        actual[k] != (legs[*k, 0], legs[*k, 1]) for k in both
    ):
        raise ValueError(f"逐日成交腿与交割不符 {path}")
    if set(holding) != {(o, i) for o in OWNERS for i in range(5)}:
        raise ValueError(f"首日持仓缺失 {path}")
    return steps, holding, legs, quotes, factors, checked


def observe(row, step, extra, quote, counters, up):
    score, ready, minimum, _, direction, status, inflight = step.observe
    score = parse_score(score)
    cutoff = int(minimum)
    why = reason(direction, status, int(inflight), score, cutoff, ready, quote, step.p)
    cost, account, risk, adverse = extra
    if cost is not None or step.t:
        raise ValueError(f"空仓有成本评分或仍新发做 T {cost} {step.t}")
    strong = int(isinstance(score, int) and score >= cutoff)
    row.observations += 1
    row.strong += strong
    row.upstream += int(up)
    row.plan += int(direction == "Buy")
    row.paused += int(status == "RiskPressure")
    row.pending += int(direction == "Buy" and int(inflight))
    counters.update(
        observations=1,
        positive=int(isinstance(score, int) and score > 0),
        strong=strong,
        negative=int(isinstance(score, int) and score <= -cutoff),
        buy_plan=int(direction == "Buy"),
        sent=int(bool(step.p)),
        upstream=int(up),
        upstream_strong=int(up) * strong,
        account_risk=int(account == 1),
        risk=int(risk == 1),
        adverse=int(adverse == 1),
        pressure=int(status == "RiskPressure"),
        no_plan=int(direction == "none" and strong),
        plan_without_signal=int(direction == "Buy" and not strong),
    )
    counters["reason_" + why] += 1
    counters[
        "gate_" + step_status(score, cutoff, direction, status, ready, step.p)
    ] += 1


def recover(path, seed, version, arm, detail=False, windows=None):
    if not detail and version != "base" and placebo(version, seed):
        check_replay(
            path.with_suffix(""), path.parent.parent / f"arm-{arm}" / str(seed)
        )
    if not detail and version == "permute" and pair(seed, "trend", "permute"):
        check_replay(
            path.with_suffix(""),
            path.parents[2] / "trend" / f"arm-{arm + 1}" / str(seed),
        )
    steps, holding, legs, quotes, factors, checked = parse(path, seed, version, detail)
    windows = set() if windows is None else windows
    episodes = []
    summary = []
    seen = 0
    for o, i in sorted(holding):
        book = Book(holding[o, i], legs[1, o, i, 0, 0], legs[1, o, i, 1, 0])
        start = book.held
        counts = Counter()
        for tick, step in sorted(steps[o, i].items()):
            if step.observe is not None:
                if book.held != int(step.observe[3]):
                    raise ValueError(
                        f"实成与观察持仓不符 {path} {tick} {o} {i} {book.held} {step.observe}"
                    )
                extra = factors.pop((o, i, tick))
                quote = quotes.pop((o, i, tick), None)
                seen += 1
                if not book.held and book.rows:
                    observe(
                        book.rows[-1], step, extra, quote, counts, (tick, i) in windows
                    )
            if not book.held and book.rows and (step.p or step.t):
                row = book.rows[-1]
                row.sent += step.p + step.t
                if not row.first_sent:
                    row.first_sent = tick
            book.apply(tick, step.buy, step.sell, step.first)
        fields = dict(
            version=version,
            arm=arm,
            seed=seed,
            owner=o,
            style=STYLES[(o - 501) % 5],
            code=CODES[i],
            reverse=int(
                preference(seed, o, 0 if version == "stress" else MODES[version])
            ),
            start=start,
            end=book.held,
        )
        episodes.extend(dict(**fields, **vars(e)) for e in book.rows)
        summary.append(dict(**fields, **summarize(book.rows), **counts))
    if detail and (quotes or factors or seen != checked or not checked):
        raise ValueError(
            f"诊断覆盖不全 {path} {len(quotes)} {len(factors)} {seen} {checked}"
        )
    return summary, episodes, checked


def totals(rows, keys):
    groups = defaultdict(Counter)
    for r in rows:
        key = tuple(r[k] for k in keys)
        n = groups[key]
        n.update(
            {
                k: v
                for k, v in r.items()
                if k
                not in {"seed", "arm", "owner", "version", "style", "code", "reverse"}
            }
        )
        n["with_exit"] += int(bool(r["exits"]))
        n["with_reentry"] += int(bool(r["reentered"]))
    columns = sorted({k for v in groups.values() for k in v})
    result = []
    for group in sorted(groups):
        record = dict(
            zip(keys, group, strict=True), **{k: groups[group][k] for k in columns}
        )
        if record.get("version") == "stress":
            for field in ("account_risk", "risk", "adverse"):
                record[field] = ""
        result.append(record)
    return result


def detail(root, out):
    folder = root.parent / "astra-r29/stress"
    with (folder / "trace/windows.csv").open() as f:
        windows = {
            (int(r["tick"]), int(r["stock"]))
            for r in csv.DictReader(f)
            if r["window"] == "upstream"
        }
    if len(windows) != 5914:
        raise ValueError("R28 B 上游窗口变化")
    out.mkdir()
    with ProcessPoolExecutor(5) as pool:
        jobs = [
            pool.submit(
                recover, folder / "detail/2001.log", 2001, "stress", 316, True, windows
            )
        ]
        for version in MODES:
            for seed in (2001, 503):
                for arm in (16, 316):
                    path = root / "detail" / version / f"arm-{arm}" / f"{seed}.log"
                    jobs.append(pool.submit(recover, path, seed, version, arm, True))
        results = [job.result() for job in jobs]
    rows = []
    events = []
    for s, e, n in results:
        print(s[0]["version"], s[0]["seed"], s[0]["arm"], "趋势核验", n, flush=True)
        rows += s
        events += e
    if sum(r["upstream"] for r in events) != 4566:
        raise ValueError("空仓窗口与 R29 不符")
    write(out / "events.csv", events)
    write(out / "choices.csv", totals(rows, ("version", "seed", "arm", "style")))
    write(
        out / "instruments.csv",
        totals(
            [r for r in rows if r["style"] == "ActiveTrader"],
            ("version", "seed", "arm", "owner", "code"),
        ),
    )


def matrix(root, out):
    out.mkdir()
    with ProcessPoolExecutor(20) as pool:
        jobs = [
            pool.submit(
                recover,
                root
                / ("trend" if v == "base" else v)
                / f"arm-{arm + int(v != 'base')}"
                / f"{seed}.log",
                seed,
                v,
                arm,
            )
            for v in MODES
            for arm in (16, 316)
            for seed in SEEDS
        ]
        results = [job.result() for job in jobs]
    rows = [r for s, _, _ in results for r in s]
    by_opening = defaultdict(set)
    for r in rows:
        by_opening[r["seed"], r["owner"], r["code"]].add(r["start"])
    if len(by_opening) != 27 * 125 or any(len(v) != 1 for v in by_opening.values()):
        raise ValueError("配对初始化持股不同")
    write(out / "cycles.csv", totals(rows, ("version", "arm", "style")))
    write(
        out / "seeds.csv",
        totals(
            [r for r in rows if r["style"] == "ActiveTrader"],
            ("version", "arm", "seed"),
        ),
    )
    write(out / "all-events.csv", [r for _, events, _ in results for r in events])


if __name__ == "__main__":
    _, which, root, out = sys.argv
    {"detail": detail, "matrix": matrix}[which](Path(root), Path(out))
