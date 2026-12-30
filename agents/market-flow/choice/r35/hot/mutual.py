"""复核双户同时转卖的外部承接、实成及撤后恢复。"""

from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import sys
import csv
import json

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "r34/hot"))
from personal import SEEDS, CODES, study, check, stamp, write, compare, flips  # noqa: E402


def mutual(pair):
    if len(pair) != 2 or pair[0]["owner"] == pair[1]["owner"]:
        return False
    return all(
        r["sell"]
        and r["ready"]
        and r["reason"] == "stay"
        and r["bid"] == r["price"] == s["price"]
        and r["depth"] == s["left"] > 0
        for r, s in (pair, pair[::-1])
    )


def recovery(book, start):
    stop = 135 if start <= 135 else 252
    for i in range(start, stop + 1):
        if book[i]:
            return i - start
    return None


def pairs(orders, trace, facts, path, v):
    groups = defaultdict(list)
    views = {(r["order"], r["tick"]): r for r in trace}
    for r in orders:
        if r["reason"] == "Voluntary":
            groups[r["end"], r["code"], r["price"]].append(r)
    hits = []
    for (t, c, p), rows in groups.items():
        if len(rows) != 2:
            continue
        pair = [views.get((r["order"], t)) for r in rows]
        if all(pair) and mutual(pair):
            for row, view in zip(rows, pair, strict=True):
                check(row["remaining"] == view["left"], row, view)
            hits.append((t, c, p, pair))
    if not hits:
        return []
    sells = defaultdict(dict)
    executed = defaultdict(int)
    for line in facts:
        ((kind, r),) = json.loads(line.split(",", 3)[3]).items()
        if (
            kind == "Submitted"
            and r["side"] == "Sell"
            and r["motive"] == {"Hot": {"style": "Momentum"}}
        ):
            sells[stamp(line), CODES[r["code"]], int(r["account"])][r["order"]] = int(
                r["qty"]
            )
        if kind == "Execution":
            executed[r["maker"]] += int(r["qty"])
    bids = defaultdict(dict)
    qty = defaultdict(dict)
    with path.with_suffix(".minute").open() as f:
        for r in csv.DictReader(f):
            tick = int(r["tick"])
            if not 16 <= tick <= 252:
                continue
            key = int(r["day"]), r["code"]
            bids[key][tick] = int(r["bid"]) if r["bid"] else 0
            qty[key][tick] = int(r["qty"])
    output = []
    for t, c, p, pair in hits:
        day, tick = (t - 1) // 255 + 1, (t - 1) % 255 + 1
        for x in sorted(pair, key=lambda r: r["owner"]):
            sale = sells[t, c, x["owner"]]
            output.append(
                dict(
                    version=v,
                    arm=x["arm"],
                    seed=x["seed"],
                    code=c,
                    day=day,
                    tick=tick,
                    price=p,
                    owner=x["owner"],
                    left=x["left"],
                    external=x["depth"],
                    age=x["age"],
                    budget=x["budget"],
                    idle=x["idle"],
                    support=x["support"],
                    need=x["required"],
                    sell_qty=sum(sale.values()),
                    sale_filled=sum(executed[k] for k in sale),
                    bid_delay=recovery(bids[day, c], tick),
                    trade_delay=recovery(qty[day, c], tick),
                )
            )
    return output


def difference(old, new):
    left, s1 = old
    right, s2 = new
    changed = sorted(
        k for k in left.keys() | right.keys() if left.get(k) != right.get(k)
    )
    if not changed:
        return []
    first = [k for k in changed if k[0] == changed[0][0]]
    for k in first:
        check(s1[k] == s2[k], k, s1[k], s2[k])
    return first


def snapshot(path):
    tickets = defaultdict(list)
    views = {}
    with path.open() as f:
        for line in f:
            if line.startswith(("HO31,", "H31,")):
                tag, t, o, c, data = line.rstrip().split(",", 4)
                if not 16 <= (int(t) - 1) % 255 + 1 <= 252:
                    continue
                k = int(t), int(o), int(c)
                if tag == "H31":
                    check(k not in views, k)
                    views[k] = data
                else:
                    tickets[k].append(data)
    return tickets, views


def first_orders(root, arm, seed):
    left, right = (
        snapshot(root / v / f"arm-{arm}" / f"{seed}.log") for v in ("base", "hot_bp")
    )
    rows = []
    for k in difference(left, right):
        t, o, c = k
        fields = left[1][k].split(",")
        rows.append(
            dict(
                arm=arm,
                seed=seed,
                day=(t - 1) // 255 + 1,
                tick=(t - 1) % 255 + 1,
                owner=o,
                code=CODES[c],
                bid=fields[5],
                ask=fields[6],
                last=fields[9],
                upper=fields[10],
                cap=fields[12],
                floor=fields[13],
                old="|".join(left[0][k]),
                new="|".join(right[0][k]),
            )
        )
    return rows


def quiet(lines):
    # R32 trial 的固定验证样本要求至少遇到一次下跌。无此信号的路径单独证明未触发自救。
    profiles = {}
    seen = set()
    facts = []
    marks = []
    for line in lines:
        if line.startswith("HP31,"):
            _, _, o, style, n, threshold, *_ = line.split(",")
            check(
                float(threshold) == 0.03
                and int(n) == 20
                and profiles.setdefault(o, style) == style,
                line,
            )
        elif line.startswith("H31,"):
            _, t, o, _, n, p, _, last, _ = line.split(",", 8)
            if not 16 <= (int(t) - 1) % 255 + 1 <= 252:
                continue
            seen.add(o)
            if (
                profiles[o] == "Momentum"
                and int(n) >= 2
                and (int(last) - int(p)) / int(p) < -0.03
            ):
                return None
        elif line.startswith(("A33,", "Y33,", "Y34,", "Z33,", "X32,")):
            marks.append(line)
        elif line.startswith("F31,"):
            facts.append(line)
    check(
        len(profiles) == 6 and seen == profiles.keys() and facts and not marks,
        profiles,
        seen,
        len(facts),
        marks[:1],
    )
    actions = []
    for line in facts:
        if not line.split(",", 3)[3].startswith('{"Submitted"'):
            continue
        item = json.loads(line.split(",", 3)[3])["Submitted"]
        if item["motive"] == {"Hot": {"style": "Momentum"}}:
            check(profiles[item["account"]] == "Momentum", item)
            actions.append(
                (stamp(line), int(item["account"]), item["code"], item["side"])
            )
    changes = flips(actions)
    stats = dict(
        orders=len(actions),
        rescue=0,
        filled=0,
        multi=0,
        triple=0,
        lost=0,
        blank=0,
        turns=sum(t[-1] <= 2 for t in changes),
        turns10=len(changes),
        sell_wait=0,
        sell_ready=0,
    )
    return stats, [], [], changes, facts


def run(job):
    root, a, seed, names = job
    rows = []
    hits = []
    prior = None
    for v in names:
        path = root / v / f"arm-{a}" / f"{seed}.log"
        with path.open() as f:
            empty = quiet(f)
        stats, orders, reviews, _, facts = (
            study(path, a, seed, "personal") if empty is None else empty
        )
        cases = pairs(orders, reviews, facts, path, v)
        hits.extend(cases)
        if v == "base":
            with (
                root.parent / "astra-r34/personal" / f"arm-{a}" / f"{seed}.log"
            ).open() as f:
                check(facts == [x for x in f if x.startswith("F31,")], path)
        if prior is None:
            prior = facts
        same, split = compare(prior, facts)
        rows.append(
            dict(
                version=v,
                arm=a,
                seed=seed,
                same=same,
                split=split,
                no_down=int(empty is not None),
                mutual=len(cases) // 2,
                **{
                    k: stats[k]
                    for k in (
                        "orders",
                        "rescue",
                        "filled",
                        "multi",
                        "triple",
                        "lost",
                        "blank",
                        "turns",
                        "turns10",
                        "sell_wait",
                        "sell_ready",
                    )
                },
            )
        )
    return rows, hits, first_orders(root, a, seed) if "hot_bp" in names else []


if __name__ == "__main__":
    root, out = map(Path, sys.argv[1:3])
    names = sys.argv[3:]
    check(names and names[0] in ("personal", "base"), names)
    print(f"14 路复核 {names}", flush=True)
    with ProcessPoolExecutor(14) as pool:
        data = list(
            pool.map(run, [(root, a, s, names) for a in (16, 316) for s in SEEDS])
        )
    out.mkdir()
    for j, file in enumerate(
        ("seeds", "mutual", "first") if "hot_bp" in names else ("seeds", "mutual")
    ):
        write(out / f"{file}.csv", [r for result in data for r in result[j]])
