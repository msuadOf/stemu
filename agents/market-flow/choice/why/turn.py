"""在首小时末次计划申买之后，追踪首次观察到卖计划的时刻。"""
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import gzip
from pathlib import Path
import sys
from report import identity, cohort
from why import HERE, CODES, SEEDS, events


def timing(history):
    reviews = sorted((t,r) for t,r in history if r not in ('Completed','SellCompleted'))
    if {r for t,r in reviews if 76<=t<=135} != {'SellPlan'}:
        return None
    buy = max(t for t,r in reviews if 16<=t<=75 and r in ('SubmitPassive','SubmitCross'))
    sell = min(t for t,r in reviews if t>buy and r=='SellPlan')
    return buy, sell, sum(r=='NoPlan' for t,r in reviews if buy<t<sell)


def sample(job):
    root, seed, ledger = job
    with (root / f'{seed}.csv').open() as f:
        dates = sorted({r['date'] for r in csv.DictReader(f)})
    history = defaultdict(list)
    with (root / f'{seed}.log').open() as f:
        for t,a,s,reason in events(f):
            day,tick = divmod(t-1,255)
            key = seed, dates[day], a, CODES[s]
            if key in ledger and 15<=tick<135:
                history[key].append((tick+1,reason))
    for_key = []
    for k, row in ledger.items():
        result = timing(history[k])
        if result:
            buy, sell, absent = result
            for_key.append(dict(seed=seed,date=k[1],account=k[2],code=k[3],group=cohort(row),
                                last_buy=buy,first_sell_plan=sell,absent=absent,
                                second_sell_qty=row['p_next_sell']))
    return for_key


if __name__ == '__main__':
    with gzip.open(HERE.parents[1]/'loss/ledger/rqfull/accounts.csv.gz','rt') as f:
        groups = defaultdict(dict)
        for r in csv.DictReader(f):
            if cohort(r) in ('loss_stop','gain_stop'):
                key = identity(r)
                groups[key[0]][key] = r
    with ProcessPoolExecutor(max_workers=7) as pool:
        data = [r for g in pool.map(sample,[(Path(sys.argv[1]),s,groups[s]) for s in SEEDS]) for r in g]
    writer = csv.DictWriter(sys.stdout,fieldnames=list(data[0]),lineterminator='\n')
    writer.writeheader()
    writer.writerows(data)
