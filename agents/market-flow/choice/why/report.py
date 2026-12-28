"""对照逐单分账，按真实申报分组后观察报价端的决定。"""
from collections import Counter, defaultdict
import csv
import gzip
import sys
from why import HERE, SEEDS, CODES, REASONS


def cohort(row):
    pnl = int(row['t_early_pnl'])
    if not pnl or int(row['t_early_net']) <= 0 or int(row['p_first_buy']) <= 0:
        return None
    return ('loss' if pnl < 0 else 'gain') + ('_again' if int(row['p_next_buy']) else '_stop')


def identity(r):
    return int(r['seed']),r['date'],int(r['account']),r['code']


def report(dest):
    with gzip.open(HERE.parents[1]/'loss/ledger/rqfull/accounts.csv.gz','rt') as f:
        ledger = {}
        for row in csv.DictReader(f):
            key = identity(row)
            if key in ledger:
                raise ValueError('账户证券日重复')
            ledger[key] = row
    data = defaultdict(Counter)
    with gzip.open(HERE/'decisions.csv.gz','rt') as f:
        for r in csv.DictReader(f):
            key = identity(r)
            if (r['code'] not in CODES or r['window'] not in ('auction','first','second','later')
                    or r['reason'] not in REASONS | {'NoPlan','SellPlan','Completed','SellCompleted'}):
                raise ValueError(f'未知评估数据 {r}')
            counter = data[key,r['window']]
            if r['reason'] in counter or int(r['n']) <= 0:
                raise ValueError(f'重复或无效计数 {r}')
            counter[r['reason']] = int(r['n'])
    if {key[0] for key,_ in data} != set(SEEDS):
        raise ValueError('种子不全')
    totals = defaultdict(Counter)
    for (key, period), counts in data.items():
        if period == 'auction':
            totals['all',period].update(counts)
            continue
        for group in ('all', key[-1]):
            totals[group,period].update(counts)
        if period in ('first','second'):
            submitted = counts['SubmitCross'] + counts['SubmitPassive'] > 0
            name = 'p_first_buy' if period == 'first' else 'p_next_buy'
            if submitted != (key in ledger and int(ledger[key][name]) > 0):
                raise ValueError(f'计划申报有无与逐笔不符 {key} {period} {counts}')
    for key, row in ledger.items():
        group = cohort(row)
        for period, field in [('first','p_first_buy'),('second','p_next_buy')]:
            if int(row[field]) and (key,period) not in data:
                raise ValueError(f'缺少计划申报入口 {key}')
            if not group:
                continue
            counts = data[key,period]
            total = totals[group,period]
            total['samples'] += 1
            total.update(counts)
            reasons = set(counts) - {'Completed','SellCompleted'}
            if not reasons:
                total['Unobserved'] += 1
            elif len(reasons) == 1:
                total['only_' + next(iter(reasons))] += 1
            else:
                total['Mixed'] += 1
    names = sorted({'Completed','SellCompleted','Unobserved','InsufficientBudget','NoGrant'}
                   .union(*totals.values()))
    out = csv.writer(dest, lineterminator='\n')
    out.writerow(['group','window',*names])
    for key, counts in sorted(totals.items()):
        out.writerow([*key, *(counts[name] for name in names)])


if __name__ == '__main__':
    report(sys.stdout)
