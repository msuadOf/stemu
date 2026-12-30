"""核对完整重放和 R20 对照，并按原始委托编号归档。"""

import os
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from orders import check, read_tape, write as publish

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r29"))
from upstream import check_replay  # noqa: E402

SEEDS = (7, 13, 42, 89, 503, 607, 709, *range(2001, 2021))


def matrix_arm(v, arm):
    check(
        arm in (16, 316) and v in ("base", "trend", "value", "permute", "cross"), v, arm
    )
    return arm + (v != "base")


def reference(root, version, a, seed, history=None):
    if version == "ask":
        check(a in (16, 316), a)
        if history is None:
            history = Path(os.environ.get("R30_HISTORY", root.parent))
        return history / "astra-r29/trial" / f"arm-{a + 1}" / str(seed)
    return root / version / f"arm-{matrix_arm(version, a)}" / str(seed)


def reconstruct(root, version, a, seed):
    key = Path(version) / f"arm-{a}" / str(seed)
    stem = root / "complete" / key
    check_replay(stem, reference(root, version, a, seed))
    rows, daily = read_tape(stem)
    out = root / "tape" / key
    publish(out.with_suffix(".csv"), rows)
    publish(out.with_suffix(".daily"), daily)
    return [dict(seed=seed, **row) for row in daily]


def compare(root, case, history=None):
    if history is None:
        history = Path(os.environ.get("R30_HISTORY", root.parent))
    if case == "original":
        # 主线全量重跑和 R29 历史主线。先验证旧版来自相同路径。
        return [
            (root / f"base/arm-{a}/{s}", history / f"astra-r29/trial/arm-{a}/{s}")
            for a in (16, 316)
            for s in SEEDS
        ]
    if case == "identity":
        return [(root / f"value/arm-17/{s}", root / f"base/arm-16/{s}") for s in SEEDS]
    if case == "stress":
        return [
            (
                root / f"detail/stress/arm-{a}/2001",
                history / f"astra-r28/b/arm-{a + 1}/2001",
            )
            for a in (16, 316)
        ]
    return [
        (
            root / f"detail/{case}/arm-{a}/{s}",
            root
            / ("base" if case == "review" else case)
            / f"arm-{matrix_arm('base' if case == 'review' else case, a)}/{s}",
        )
        for a in (16, 316)
        for s in (503, 2001)
    ]


if __name__ == "__main__":
    root = Path(sys.argv[1])
    with ProcessPoolExecutor(16) as executor:
        if sys.argv[2] == "tape":
            v, a = sys.argv[3], int(sys.argv[4])
            futures = [executor.submit(reconstruct, root, v, a, seed) for seed in SEEDS]
            days = [row for f in futures for row in f.result()]
            check(len(days) == 675, v, a)
            publish(root / "tape" / v / f"arm-{a}.csv", days)
            print(
                v,
                a,
                len(days),
                sum(r["submitted"] for r in days),
                sum(r["volume"] == 0 for r in days),
            )
        else:
            for case in sys.argv[2:]:
                jobs = [
                    executor.submit(check_replay, *args) for args in compare(root, case)
                ]
                for job in jobs:
                    job.result()
                print(
                    case,
                    len(jobs),
                    "日线、分时、计划、申报成交及交割均一致",
                    flush=True,
                )
