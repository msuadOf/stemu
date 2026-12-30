"""独立验证加诊断和追加剂量前后的标准市场与账户事件序列。"""

from compare import m, require
from pathlib import Path
from concurrent.futures import ProcessPoolExecutor
from itertools import product
import sys


def verify(job):
    root, v, ref, a, s = job
    rel = Path(f"arm-{a}", str(s))
    actual, expected = (root / k / rel for k in (v, ref))
    m.check_replay(actual, expected)

    def streams(stem):
        by_label = {key: [] for key in ("R31", "X32", "F31", "N31", "J31")}
        with stem.with_suffix(".log").open() as f:
            for line in f:
                k = line.partition(",")[0]
                if k in by_label:
                    by_label[k].append(line)
        # 交易部并行写入，跨股票行顺序不稳定。稳定排序只分隔股票，同股申报和拒单保留原时序。
        for label, slot in (("N31", 2), ("J31", 1)):
            by_label[label].sort(key=lambda line: int(line.split(",", 3)[slot]) >> 32)
        return by_label

    x, y = streams(actual), streams(expected)
    for k in x:
        require(x[k] == y[k], v, a, s, k)
        # 无自救复核或无拒单时对应的事件流合法为空。
        if k not in ("J31", "X32"):
            require(x[k], v, a, s, k)
    return dict(
        version=v, reference=ref, arm=a, seed=s, **{k: len(z) for k, z in x.items()}
    )


def main(root, out, pairs):
    jobs = [
        (root, *pair.split("="), a, s)
        for pair, a, s in product(pairs, [16, 316], m.SEEDS)
    ]
    print("14 路核对", len(jobs), "局", flush=True)
    with ProcessPoolExecutor(14) as p:
        m.write(out, list(p.map(verify, jobs)))


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3:])
