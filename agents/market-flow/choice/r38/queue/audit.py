"""核对窄档报价决策的成交库存、原排队年龄和订单结果。"""

from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import product
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r36/trade"))
from t_queue import Order, check, priority, read, read_minutes, stamp, write  # noqa: E402


def study(orders: list[Order], lines, quiet=None, samples=None):
    sent = {}
    book = defaultdict(list)
    fills = defaultdict(list)
    for x in orders:
        k = x.t, x.i, x.owner, x.buy
        check(k not in sent, k)
        sent[k] = x
        d = (x.t - 1) // 255
        book[d, x.i, x.owner, x.buy].append(x)
        for tick, q in x.fills:
            fills[d, x.i, x.owner].append((tick, q if x.buy else -q))

    n = Counter()
    seen = set()
    for line in lines:
        if not line.startswith("Q38,"):
            continue
        _, t, i, o, side, *values = line.split(",")
        old, new, bid, ask, net, qty, age, risk, visible, own = map(int, values)
        t, i, o = map(int, (t, i, o))
        d, buy = (t - 1) // 255, side == "Buy"
        k = t, i, o, buy
        check(k not in seen and side in ("Buy", "Sell") and 0 < bid < ask, line)
        seen.add(k)
        check(min(old, new, qty, age, risk, visible) > 0 and own >= 0, line)
        check(old < ask if buy else old > bid, line)
        # 只使用上拍末以前的真实回报，剔除当拍后续成交。
        delta = sum(q for u, q in fills[d, i, o] if u < t)
        prior = priority(book[d, i, o, buy], t)
        check(net == delta, line, delta)
        check(prior is not None and t - prior.t == age, line, prior)

        n["checked"] += 1
        if (ask - bid) * 10000 > 3 * bid:
            reason = "wide"
        else:
            n["narrow"] += 1
            if age * 100 < risk * 3:
                reason = "early"
            elif visible <= own:
                reason = "own_only"
            elif net == 0:
                reason = "flat"
            elif (net > 0) == buy:
                reason = "wrong_side"
            elif abs(net) < qty:
                reason = "small"
            elif (buy and old > bid) or (not buy and old < ask):
                reason = "already"
            elif old == new:
                reason = "capped"
            else:
                reason = "changed"
        n[reason] += 1
        prior_quiet = (
            quiet is not None
            and (31 <= stamp(t) <= 135 or 151 <= stamp(t) <= 252)
            and quiet[t - 1, i][0] >= 15
        )
        if prior_quiet:
            n["prior_checked"] += 1
            n["prior_" + reason] += 1
        check((old != new) == (reason == "changed"), reason, line)
        if old == new:
            continue
        check(new == (bid + 1 if buy else ask - 1), line)
        n["over_one_cent"] += int(abs(new - old) > 1)
        n["cross"] += int(ask - bid == 1)
        opposite = priority(book[d, i, o, not buy], t)
        if opposite is not None and (
            new >= opposite.limit if buy else new <= opposite.limit
        ):
            check(k not in sent, line, opposite)
            n["own_cross"] += 1
            n["prior_own_cross"] += int(prior_quiet)
        if k not in sent:
            n["unsent"] += 1
            continue
        x = sent[k]
        check(x.limit == new and x.qty <= qty, x, line)
        n["sent"] += 1
        n["filled"] += int(bool(x.fills))
        n["active"] += int(x.initial_taker)
        n["aborted"] += int(x.reason == "Aborted")
        if prior_quiet:
            n["prior"] += 1
            n["prior_active"] += int(x.initial_taker)
            n["prior_filled"] += int(bool(x.fills))
            if samples is not None:
                samples.append((d + 1, stamp(t), i, x.oid, x.initial_taker))
    return n


def stem_for(job):
    root, batch, version, arm, seed = job
    return root / batch / version / f"arm-{arm}" / str(seed)


def completed(stem):
    daily, log = stem.with_suffix(".csv"), stem.with_suffix(".log")
    if (
        not daily.exists()
        or not log.exists()
        or len(daily.read_text().splitlines()) != 126
    ):
        return False
    with log.open("rb") as f:
        f.seek(max(0, log.stat().st_size - 8192))
        tail = f.read()
    return tail.endswith(b"]\n") and tail.splitlines()[-1].startswith(b"W30,")


def process(job):
    _, batch, version, arm, seed = job
    stem = stem_for(job)
    orders, updates = read(stem, {})
    quiet, _ = read_minutes(stem)
    examples = []
    with stem.with_suffix(".log").open() as f:
        n = study(list(orders.values()), f, quiet, examples)
    check(n["checked"] and not updates, stem)
    return batch or "main", version, arm, seed, n, examples


def main(root, out):
    jobs = []
    for batch in ("", "confirm"):
        seeds = list(map(int, (root / batch / "log/seeds").read_text().split()))
        check(len(set(seeds)) == len(seeds) == 7, seeds)
        jobs.extend(
            product([root], [batch], ["queue_only", "t_cost_guard"], [16, 316], seeds)
        )
    unfinished = [str(stem_for(j)) for j in jobs if not completed(stem_for(j))]
    check(not unfinished, "未完成的实验", unfinished)
    totals = defaultdict(Counter)
    cols = (
        "checked wide narrow early own_only flat wrong_side small already capped "
        "changed over_one_cent cross unsent own_cross sent aborted filled active prior_checked prior_wide "
        "prior_early prior_own_only prior_flat prior_wrong_side prior_small prior_already prior_capped prior_changed prior_own_cross prior prior_filled prior_active"
    ).split()
    print("窄档决策复核，56 局，14 路", flush=True)
    with ProcessPoolExecutor(14) as pool:
        for b, v, a, s, n, examples in pool.map(process, jobs):
            totals[b, v, a].update(n)
            if examples:
                print(b, v, a, s, examples, flush=True)
    out.mkdir()
    rows = [
        dict(batch=b, version=v, arm=a, **{k: n[k] for k in cols})
        for (b, v, a), n in totals.items()
    ]
    write(out / "eligibility.csv", rows)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
