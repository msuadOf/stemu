"""按本人逐笔重建风险占用，复算原基数、取小、学习、预算和实际成交。"""

import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r20.metrics.metrics import SEEDS, write  # noqa: E402
from r25.clock_audit import verify  # noqa: E402
from r26.response import size  # noqa: E402
from r27.sizing import measure, opening  # noqa: E402
from r27.tables import matrix  # noqa: E402
from r23.compare import read  # noqa: E402


def check_size(initial, held, total, strength, cap, raw):
    if raw != int(min(initial, held) * (0.002 + 0.008 * strength)) or held > total:
        raise ValueError("当拍股数与取小公式不符")
    fixed, current = measure(initial, held, strength, cap)
    full = measure(initial, total, strength, cap)[1]
    return fixed, current, min(fixed, current), min(fixed, full)


class Ledger:
    def __init__(self, anchors):
        self.initial = anchors
        self.held = anchors.copy()
        self.open = Counter()
        self.pending = Counter()
        self.left = {}

    def event(self, line):
        _, day, tick, i, o, kind, m, side, qty, order = line.split(",")
        key = int(i), int(o)
        tag = int(day), key, int(order)
        q = int(qty)
        if q <= 0 or m not in ("T", "P") or side not in ("B", "S"):
            raise ValueError(line)
        if (m, side) == ("T", "B"):
            if kind == "N":
                if tag in self.left:
                    raise ValueError(line)
                self.left[tag] = q
                self.pending[key] += q
            elif kind in ("F", "C"):
                if (
                    tag not in self.left
                    or q > self.left[tag]
                    or (kind == "C" and q != self.left[tag])
                ):
                    raise ValueError(line)
                self.pending[key] -= q
                self.left[tag] -= q
                if not self.left[tag]:
                    del self.left[tag]
            else:
                raise ValueError(line)
        elif kind != "F":
            raise ValueError(line)
        if kind == "F":
            delta = q if side == "B" else -q
            self.held[key] += delta
            if self.held[key] < 0:
                raise ValueError(line)
            change = delta if m == "T" else 0
            self.open[key] = min(self.held[key], max(0, self.open[key] + change))
        return int(day), int(tick), key, kind, m, side, q

    def check(self, line):
        v = line.split(",")
        key = int(v[2]), int(v[3])
        bp, initial, held, net, pending, want, actual = map(int, v[5:])
        if (initial, held, net, pending) != (
            self.initial[key],
            self.held[key],
            self.open[key],
            self.pending[key],
        ) or bp <= 0:
            raise ValueError(f"库存不一致 {line}")
        room = max(0, initial * bp - 1000 * (net + pending)) // 100000 * 100
        if min(room, want) != actual:
            raise ValueError(f"额度不符 {line}")
        return actual

    def end(self):
        if self.left or any(self.pending.values()):
            raise ValueError(f"日终预占未释放 {len(self.left)}")


def scan(job):
    path, version, price, days = job
    with path.open() as f:
        anchors = opening(f, {(i, o) for i in range(5) for o in range(501, 526)})
    risk = version == "b"
    book = Ledger(anchors)
    total = anchors.copy()
    flows, proof = Counter(), Counter()
    z, y, w, orders, fills = {}, {}, {}, {}, Counter()
    last_day = 0
    with path.open() as f:
        for line in f:
            if not line.startswith(("O,", "K28,", "Y,", "Z,", "W28,")):
                continue
            v = line.strip().split(",")
            if v[0] == "Z" and (len(v) == 6 or v[1] == "S"):
                continue
            if v[0] in ("O", "K28"):
                day, tick, i = map(int, v[1:4])
                if day != last_day:
                    book.end()
                    last_day = day
                if v[0] == "K28":
                    event = book.event(line)
                    if event[3] != "C":
                        proof[event] += 1
                    continue
                q = int(v[7])
                if v[4] == "N":
                    if v[5:7] == ["T", "B"]:
                        owner = int(v[8])
                        key = (day - 1) * 255 + tick, i, owner
                        if key in orders:
                            raise ValueError(f"同拍多笔做 T 买单 {line}")
                        orders[key] = q
                        flows[day, tick, (i, owner), "N", "T", "B", q] += 1
                else:
                    for n, side in enumerate(("B", "S")):
                        if v[5 + n] in ("T", "P"):
                            owner = int(v[8 + n])
                            total[i, owner] += q if n == 0 else -q
                            flows[day, tick, (i, owner), "F", v[5 + n], side, q] += 1
                            if n == 0 and v[5] == "T":
                                fills[(day - 1) * 255 + int(v[10]), i, owner] += q
                continue
            key = t, i, o = tuple(map(int, v[1:4]))
            if not 1 <= t <= days * 255:
                raise ValueError(line)
            if v[0] == "Z":
                initial, held = map(int, v[4:6])
                if key in z or anchors[i, o] != initial:
                    raise ValueError(line)
                z[key] = check_size(
                    initial, held, total[i, o], float(v[6]), int(v[7]), int(v[8])
                )
            elif v[0] == "Y":
                q, r, a, b, n = map(int, v[5:])
                if key in y or v[4] not in ("dip", "narrow") or size(q, r, a, b) != n:
                    raise ValueError(line)
                y[key] = v[4], q, n
            else:
                if key in w:
                    raise ValueError(line)
                w[key] = v[4], int(v[10]), book.check(line), int(v[9])
    book.end()
    if (
        not z
        or (
            risk
            and (
                flows != proof
                or not proof
                or book.held != total
                or w.keys() != y.keys()
            )
        )
        or (not risk and (proof or w))
    ):
        raise ValueError(f"成交腿、预占或预算覆盖有误 {path}")
    if {k for k, v in y.items() if v[0] == "dip"} != {k for k, v in z.items() if v[2]}:
        raise ValueError("低吸候选与学习覆盖不一致")
    if not fills.keys() <= orders.keys() <= y.keys():
        raise ValueError("做 T 买入缺原始决策")
    summary = Counter()
    stopped = set()
    for k in sorted(z.keys() | y.keys()):
        t, i, o = k
        branch, before, want = y.get(k, ("dip", 0, 0))
        label, expected, allowed, pending = w.get(k, (branch, want, want, 0))
        q = orders.get(k, 0)
        if (branch, want) != (label, expected) or not fills[k] <= q <= allowed:
            raise ValueError(f"委托或实成不符 {k}")
        if days == 40 and not (i == 0 and o == 512 and 25 * 255 < t <= 39 * 255):
            continue
        if branch == "dip":
            fixed, current, small, full = z[k]
            if before != small or small > current or small > fixed:
                raise ValueError(k)
            summary.update(
                dip=1,
                reverse=int(fixed > current),
                excess=fixed - small,
                vs_total=int(full != small),
                total_extra=full - small,
            )
        paused = want > 0 and not allowed
        resume = (i, o) in stopped and q > 0
        if paused:
            stopped.add((i, o))
        if resume:
            stopped.remove((i, o))
        summary.update(
            want=want,
            reduced=int(want > allowed),
            blocked=int(paused),
            pending=int(pending > 0),
            resumed=int(resume),
            allowed=allowed,
            submitted=q,
            filled=fills[k],
        )
    return dict(
        version=version, price=price, seed=path.stem, **{k: summary[k] for k in FIELDS}
    )


FIELDS = "dip reverse excess vs_total total_extra want reduced blocked pending resumed allowed submitted filled".split()


def audit(root):
    long = root / "long"
    for name, base, days in [
        ("replay", long / "opening", 40),
        ("low", root / "a/arm-16", 25),
        ("a", root / "a/arm-317", 25),
        ("b", root / "b/arm-317", 25),
    ]:
        verify(long / name / "2001", base / "2001", days)
    jobs = [
        (root / v / f"arm-{arm}" / f"{seed}.log", v, p, 25)
        for v in ("a", "b")
        for p, arm in (("original", 17), ("200", 317))
        for seed in SEEDS
    ]
    jobs += [(long / v / "2001.log", v, "512", 40) for v in ("a", "b")]
    with ProcessPoolExecutor(24) as pool:
        rows = list(pool.map(scan, jobs))
    out = root / "results"
    out.mkdir()
    write(out / "inventory.csv", rows)
    for v, old, names in [
        ("a", root.parent / "astra-r27/learn", ("R27", "A")),
        ("b", root / "a", ("A", "B")),
    ]:
        matrix(root / v, v, old)
        for table in ("versions", "seeds", "paired"):
            data = read(root / v / (table + ".csv"))
            for row in data:
                if "anchor" in row:
                    row["anchor"] = dict(
                        zip(("current", "opening"), names, strict=True)
                    )[row["anchor"]]
            write(out / f"{v}-{table}.csv", data)


if __name__ == "__main__":
    audit(Path(sys.argv[1]))
