"""逐笔核对开局预算、同拍原公式和真实买腿。仅处理每进程一局的 R27 研究数据。"""

import sys
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from r20.metrics.metrics import CODES, SEEDS, write  # noqa: E402
from r25.clock_audit import verify  # noqa: E402
from r26.response import size  # noqa: E402


def measure(initial, held, intensity, cap):
    if not (
        initial >= 0
        and held >= 100
        and 0.15 <= intensity <= 1
        and 0 <= cap <= 40000
        and cap % 100 == 0
    ):
        raise ValueError("低吸基数或资金上限有误")
    return tuple(
        min(cap, max(100, int(h * (0.002 + 0.008 * intensity)))) // 100 * 100
        for h in (initial, held)
    )


def opening(lines, keys):
    anchors, end, net = {}, {}, Counter()
    for row in lines:
        if row.startswith("J27,"):
            o, i, q = map(int, row.split(",")[1:])
            if (i, o) in anchors or q < 0:
                raise ValueError(f"预算异常 {row}")
            anchors[i, o] = q
        elif row.startswith("I,1,"):
            v = row.split(",")
            if v[4] == "Inst":
                k = int(v[3]), int(v[5])
                if k in end:
                    raise ValueError(f"重复日末持股 {row}")
                end[k] = int(v[8])
        elif row.startswith("L,1,"):
            o, i, side, q = map(int, row.split(",")[2:6])
            if side not in (0, 1) or q <= 0:
                raise ValueError(f"错误交割 {row}")
            net[i, o] += q if side == 0 else -q
    if (
        anchors.keys() != keys
        or end.keys() != keys
        or not net.keys() <= keys
        or any(end[k] - net[k] != anchors[k] for k in keys)
    ):
        raise ValueError("开局锚与第一日持股及交割不一致")
    return anchors


def check(lines, anchors, learn, days):
    z, y, orders, fills = {}, {}, {}, Counter()
    for line in lines:
        if line.startswith("Z,"):
            v = line.strip().split(",")
            if len(v) == 6 or v[1] == "S":
                continue
            t, i, o, initial, held = map(int, v[1:6])
            strength, cap, raw = float(v[6]), int(v[7]), int(v[8])
            key = t, i, o
            if (
                len(v) != 9
                or key in z
                or not 1 <= t <= days * 255
                or anchors[i, o] != initial
                or raw != int(initial * (0.002 + 0.008 * strength))
            ):
                raise ValueError(f"重复或错误基数 {line}")
            z[key] = measure(initial, held, strength, cap)
        elif line.startswith("Y,"):
            v = line.strip().split(",")
            if v[4] != "dip":
                continue
            key = tuple(map(int, v[1:4]))
            q, r, a, b, n = map(int, v[5:])
            if not learn or key in y or size(q, r, a, b) != n:
                raise ValueError(f"折减异常 {line}")
            y[key] = q, n, r, a, b
        elif line.startswith("O,"):
            v = line.strip().split(",")
            if v[5] != "T":
                continue
            d, i, q, o = map(int, (v[1], v[3], v[7], v[8]))
            if v[4] == "N":
                if v[6] == "B":
                    k = (d - 1) * 255 + int(v[2]), i, o
                    if k in orders:
                        raise ValueError(f"重复买入 {line}")
                    orders[k] = q
            else:
                fills[(d - 1) * 255 + int(v[10]), i, o] += q
    if not z or (learn and y.keys() != {k for k, (n, _) in z.items() if n > 0}):
        raise ValueError("低吸候选与学习记录不一致")
    result = defaultdict(Counter)
    for k, (new, shadow) in z.items():
        t, i, o = k
        adjusted = new
        # 同一拍保持个人回款、抽样与现金不变，只对减仓后的放大部分设上限。
        limited = min(new, shadow)
        if learn and new > 0:
            before, adjusted, r, a, b = y[k]
            limited = size(limited, r, a, b)
            if new != before:
                raise ValueError(f"学习前已改变基数 {k}")
        q = orders.get(k, 0)
        if limited > adjusted or q > adjusted or fills[k] > q:
            raise ValueError(f"受理或成交超量 {k}")
        result[(t - 1) // 255 + 1, i, o].update(
            decisions=1,
            larger=int(new > shadow),
            smaller=int(new < shadow),
            same=int(new == shadow),
            shadow=shadow,
            budget=new,
            added=max(0, new - shadow),
            removed=max(0, shadow - new),
            adjusted=adjusted,
            tickets=int(q > 0),
            accepted=q,
            filled=fills[k],
            limited=limited,
            changed=int(limited < adjusted),
            affected_fills=fills[k] if limited < adjusted else 0,
            over=max(0, fills[k] - limited),
        )
    return result


def scan(job):
    path, v, price, days = job
    keys = {(i, o) for i in range(5) for o in range(501, 526)}
    with path.open() as f:
        anchors = opening(f, keys)
    with path.open() as f:
        rows = check(f, anchors, v == "learn", days)
    agg = defaultdict(Counter)
    for (d, i, o), row in rows.items():
        if days == 40:
            if i == 0 and 26 <= d <= 39:
                agg["512" if o == 512 else "others"].update(row)
        else:
            for c in ("all", CODES[i]):
                agg[c].update(row)
    return v, price, int(path.stem), agg


def audit(root, v):
    ref = {"base": "both", "learn": "learn"}[v]
    long = root / "long"
    for a, b, days in [
        (ref + "Replay", long / ref, 40),
        (ref + "Low", root / v / "arm-16", 25),
        (v + "New", root / v / "arm-317", 25),
    ]:
        verify(long / a / "2001", b / "2001", days)
    if v == "learn":
        for name in ("main", "visible"):
            verify(long / (name + "Replay") / "2001", long / name / "2001", 40)
    jobs = [
        (root / v / f"arm-{a}/{seed}.log", v, p, 25)
        for a, p in [(17, "original"), (317, "200")]
        for seed in SEEDS
    ]
    for name in [v] if v == "base" else [v, "main", "visible"]:
        jobs.append((long / (name + "New") / "2001.log", name, "long", 40))
    total = defaultdict(Counter)
    with ProcessPoolExecutor(24) as pool:
        for variant, p, seed, agg in pool.map(scan, jobs):
            for c, row in agg.items():
                total[variant, p, c].update(row)
    write(
        root / v / "sizing.csv",
        [
            dict(variant=name, price=p, group=c, **r)
            for (name, p, c), r in sorted(total.items())
        ],
    )


if __name__ == "__main__":
    audit(Path(sys.argv[1]), sys.argv[2])
