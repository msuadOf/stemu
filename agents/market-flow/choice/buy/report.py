"""对照连跌后的逐笔主动买入，保留完全没有投资计划申买的股票日。"""
from collections import Counter, defaultdict
import csv
import gzip
from statistics import median
import sys
from wait import HERE, PRIMARY, VERIFY, write


def summarize(rows):
    waiting = [r for r in rows if int(r['wait'])]
    switched = [r for r in waiting if int(r['active'])]
    incomplete = [r for r in waiting if int(r['first_filled']) < int(r['first_qty'])]
    zero = [r for r in incomplete if not int(r['first_filled'])]
    return dict(plans=len(rows), active=sum(int(r['active']) for r in rows),
                immediate=sum(r['delay']=='0' for r in rows),
                wait=len(waiting), switch=len(switched),
                switch_qty=sum(int(r['active']) for r in switched),
                delay_median=median(int(r['delay']) for r in switched) if switched else '',
                before_end=sum(int(r['start'])+int(r['delay'])<int(r['first_end']) for r in switched),
                unfilled=sum(not any(int(r[k]) for k in ('active','passive','auction','same')) for r in waiting),
                cancel=sum(r['first_reason'] in ('Voluntary','Reprice') for r in waiting),
                early_cancel=sum(r['first_reason'] in ('Voluntary','Reprice') and int(r['first_end'])<=192
                                 for r in waiting),
                day_end=sum(r['first_reason']=='DayEnd' for r in waiting),
                incomplete=len(incomplete),
                incomplete_again=sum(int(r['orders'])>1 for r in incomplete),
                incomplete_switch=sum(int(r['active'])>0 for r in incomplete),
                incomplete_early=sum(int(r['start'])<=192 for r in incomplete),
                first_no_fill=len(zero),
                zero_again=sum(int(r['orders'])>1 for r in zero),
                zero_switch=sum(int(r['active'])>0 for r in zero))


def reports(rows):
    folder = HERE.parents[1] / 'loss' / 'dip' / 'rqfull'
    def key(r):
        return r['seed'], r['date'], r['code']

    with (folder/'windows.csv').open() as f:
        windows = {key(r):r['result'] for r in csv.DictReader(f)}
    expected = Counter()
    with (folder/'buyers.csv').open() as f:
        for r in csv.DictReader(f):
            if r['kind'] == 'InstitutionPlan':
                expected[key(r)] += int(r['qty'])
    by_day = defaultdict(list)
    seen = set()
    for r in rows:
        plan = key(r), r['account'], r['plan']
        if plan in seen or int(r['seed']) not in PRIMARY | VERIFY:
            raise ValueError('重复计划或未知种子')
        seen.add(plan)
        by_day[key(r)].append(r)
    for day in windows:
        if sum(int(r['active']) for r in by_day[day]) != expected[day]:
            raise ValueError(f'{day} 计划主动买量和独立逐笔归因不符')
    yield dict(sample='full', result='all', days=1750, no_plan=1750-sum(bool(p) for p in by_day.values()),
               **summarize(rows))
    for sample in ['all', 'primary', 'verify'] + sorted({k[2] for k in windows}):
        for result in sorted(set(windows.values())):
            days = [k for k,v in windows.items() if v==result and
                    sample in ('all', k[2], 'primary' if int(k[0]) in PRIMARY else 'verify')]
            yield dict(sample=sample, result=result, days=len(days), no_plan=sum(not by_day[k] for k in days),
                       **summarize([r for k in days for r in by_day[k]]))


if __name__ == '__main__':
    with gzip.open(HERE/'plans.csv.gz', 'rt') as f:
        write(sys.stdout, list(reports(list(csv.DictReader(f)))))
