"""将主线 54 局的实际评分与清仓后的首次买回逐段关联。"""

import sys
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
from collections import Counter, defaultdict

from roster import SEEDS, write


def step_status(score, minimum, direction, status, ready, sent):
    if sent and (direction != "Buy" or status != "active"):
        raise ValueError("方向买入申报与在执行计划冲突")
    if not isinstance(score, int) or score < minimum:
        return "below"
    if direction == "Sell":
        return "selling"
    if direction == "none":
        return "missing" if ready == "missing" else "no_plan"
    if status == "RiskPressure":
        return "pressure"
    if status != "active":
        return "other_pause"
    return "sent" if sent else "waiting"


def episode_status(e):
    if e["entry_tick"]:
        return "bought"
    if e["sent"]:
        return "not_filled"
    if e["plan"]:
        return "plan_only"
    if e["strong"]:
        return "no_plan"
    return "below" if e["observations"] else "unobserved"


def job(root, seed, arm):
    from cycles import recover, check_replay

    stem = root / "complete" / "base" / f"arm-{arm}" / str(seed)
    check_replay(stem, root / "base" / f"arm-{arm}" / str(seed))
    return recover(stem.with_suffix(".log"), seed, "base", arm, True)


def main(root, out):
    from cycles import totals

    out.mkdir()
    with ProcessPoolExecutor(14) as pool:
        jobs = [pool.submit(job, root, s, a) for a in (16, 316) for s in SEEDS]
        data = [job.result() for job in jobs]
    print("全部核对趋势", sum(n for _, _, n in data), flush=True)
    rows = [r for s, _, _ in data for r in s]
    events = [e for _, es, _ in data for e in es]
    stages = defaultdict(Counter)
    for e in events:
        stages[e["arm"], e["style"]][episode_status(e)] += 1
    result = totals(rows, ("arm", "style"))
    for r in result:
        counts = stages[r["arm"], r["style"]]
        cols = ("bought", "not_filled", "plan_only", "no_plan", "below", "unobserved")
        r.update({"episode_" + k: counts[k] for k in cols})
        if sum(counts.values()) != r["exits"] or counts["bought"] != r["reentered"]:
            raise ValueError("清仓分支并未覆盖全部回合")
        votes = sum(v for k, v in r.items() if k.startswith("gate_"))
        if votes != r["observations"] or votes - r["gate_below"] != r["strong"]:
            raise ValueError("过线分支未覆盖完整")
    write(out / "full.csv", result)
    write(out / "episodes.csv", events)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
