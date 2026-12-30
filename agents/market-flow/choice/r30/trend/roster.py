"""按独立种子流复算名册，与两个价档和三个版本的真实开局逐户核对。"""

import csv
import sys
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
from functools import lru_cache

MODES = {"base": 0, "trend": 1, "permute": 2}
SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2021))
OWNERS = range(501, 526)
RANGES = {
    "DeepValue": ((800, 1600), (2000, 4000), (3000, 5000), (3, 5)),
    "Growth": ((600, 1200), (1200, 2400), (2000, 3500), (2, 4)),
    "Balanced": ((500, 1000), (1000, 2000), (1800, 3000), (2, 4)),
    "Defensive": ((300, 800), (600, 1400), (1000, 2000), (1, 3)),
    "ActiveTrader": ((100, 500), (400, 1200), (800, 1800), (1, 3)),
}
STYLES = tuple(RANGES)
MASK = (1 << 64) - 1
FIELDS = (
    "seed",
    "owner",
    "style",
    "loss",
    "loss_bp",
    "profit_bp",
    "pause_bp",
    "resume_bp",
    "failures",
    "adverse_bp",
    "draw",
    "original",
    "reverse",
    "split",
)


def draw(state):
    state = (state + 0x9E3779B97F4A7C15) & MASK
    x = (state ^ (state >> 30)) * 0xBF58476D1CE4E5B9 & MASK
    x = (x ^ (x >> 27)) * 0x94D049BB133111EB & MASK
    return state, x ^ (x >> 31)


def stream(seed, tag, owner, number):
    state = 0xCBF29CE484222325
    for b in tag.encode() + owner.to_bytes(8, "little"):
        state = ((state ^ b) * 0x100000001B3) & MASK
    state ^= seed
    result = []
    for _ in range(number):
        state, x = draw(state)
        result.append(x)
    return result


@lru_cache(maxsize=None)
def permuted(seed):
    rows = [
        expected(seed, o, 0) for o in OWNERS if STYLES[(o - 501) % 5] == "ActiveTrader"
    ]
    count = sum(r["original"] for r in rows)
    order = sorted((r["draw"], r["owner"]) for r in rows)
    return frozenset(o for _, o in order[:count])


def expected(seed, owner, split):
    if split not in MODES.values() or owner not in OWNERS:
        raise ValueError("未知趋势实验或机构")
    style = STYLES[(owner - 501) % 5]
    head, *rest = stream(seed, "institution-experience-policy", owner, 6)
    loss = "HoldOrAdd" if head < (1 << 63) else "PauseAndReview"
    loss_bp, profit_bp, pause_bp, failures, adverse_bp = [
        lo + int(((x >> 11) / (1 << 53)) * (hi - lo + 1))
        for (lo, hi), x in zip((*RANGES[style], (300, 1000)), rest, strict=True)
    ]
    (trend,) = stream(seed, "institution-trend-preference", owner, 1)
    normal = style == "ActiveTrader" and loss == "HoldOrAdd"
    if split == 2:
        reverse = owner in permuted(seed)
    else:
        reverse = style == "ActiveTrader" and (trend < (1 << 63) if split else normal)
    return dict(
        zip(
            FIELDS,
            (
                seed,
                owner,
                style,
                loss,
                loss_bp,
                profit_bp,
                pause_bp,
                pause_bp // 2,
                failures,
                adverse_bp,
                trend,
                int(normal),
                int(reverse),
                int(split),
            ),
            strict=True,
        )
    )


def validate(rows, seed, split):
    if sorted(rows, key=lambda r: r["owner"]) != [
        expected(seed, o, split) for o in OWNERS
    ]:
        raise ValueError(f"逐户复算不符或名册不全，种子 {seed}，独立趋势 {split}")


def read(path, seed, split):
    rows = []
    with path.open() as f:
        for line in f:
            if line.startswith("B30,"):
                x = line.rstrip().split(",")[1:]
                rows.append(
                    {
                        key: v if key in {"style", "loss"} else int(v)
                        for key, v in zip(FIELDS, x, strict=True)
                    }
                )
    validate(rows, seed, split)
    return sorted(rows, key=lambda r: r["owner"])


def collect(root, version, seed):
    arms = [
        read(root / version / f"arm-{a}" / f"{seed}.log", seed, MODES[version])
        for a in (16, 316)
    ]
    if arms[0] != arms[1]:
        raise ValueError("双价风格或风险阈值分叉")
    return arms[0]


def stats(rows):
    if not rows:
        raise ValueError("空样本")
    hold = sum(r["loss"] == "HoldOrAdd" for r in rows)
    reverse = sum(r["reverse"] for r in rows)
    both = sum(r["loss"] == "HoldOrAdd" and r["reverse"] for r in rows)
    return dict(
        n=len(rows),
        hold=hold,
        pause=len(rows) - hold,
        reverse=reverse,
        follow=len(rows) - reverse,
        hold_reverse=both,
        pause_reverse=reverse - both,
        changed=sum(r["original"] != r["reverse"] for r in rows),
    )


def write(path, rows):
    if not rows:
        raise ValueError(f"空表 {path}")
    with path.open("x", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def main(root, out):
    out.mkdir()
    people, summary = [], []
    with ProcessPoolExecutor(12) as pool:
        jobs = {(v, s): pool.submit(collect, root, v, s) for v in MODES for s in SEEDS}
        for (version, seed), job in jobs.items():
            rows = job.result()
            people += rows
            summary.append(
                dict(
                    version=version,
                    seed=seed,
                    style="ActiveTrader",
                    **stats([r for r in rows if r["style"] == "ActiveTrader"]),
                )
            )
    for v in MODES:
        for style in (*STYLES, "all"):
            selected = [
                r
                for r in people
                if r["split"] == MODES[v] and (style == "all" or r["style"] == style)
            ]
            summary.append(dict(version=v, seed="all", style=style, **stats(selected)))
            print(summary[-1], flush=True)
    write(out / "roster.csv", summary)
    write(out / "accounts.csv", people)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
