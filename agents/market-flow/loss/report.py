"""并列观察按相同股票日配对的开板变化与逐笔样本，二者覆盖范围不同。"""
import csv
import gzip
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
for folder in ('ledger', 'dip'):
    sys.path.insert(0, str(HERE / folder))
import split
import dip
import windows

VERSIONS = ('rqfull', 'lsseal', 'lspause', 'lsage')


def paired(base, trial):
    """同日均封涨、其中新增开板、避免开板、失去封涨、新增封涨。"""
    common = worse = better = lost = added = 0
    for (a, x), (b, y) in zip(base, trial, strict=True):
        if int(a) and int(b):
            common += 1
            worse += int(y) > int(x)
            better += int(y) < int(x)
        elif int(a):
            lost += 1
        elif int(b):
            added += 1
    return common, worse, better, lost, added


def read(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def continuation(rows):
    """仅比较首小时原本就有计划申买的做 T 净买入组。"""
    samples = {}
    for r in rows:
        pnl = int(r['t_early_pnl'])
        if int(r['t_early_net']) <= 0 or int(r['p_first_buy']) <= 0 or not pnl:
            continue
        group = 'loss' if pnl < 0 else 'gain'
        for seed in (r['seed'], 'all'):
            counts = samples.setdefault(seed, dict(loss=0, loss_again=0, gain=0, gain_again=0))
            counts[group] += 1
            counts[group + '_again'] += int(r['p_next_buy']) > 0
    for seed in sorted(samples, key=lambda k: (k == 'all', int(k) if k != 'all' else 0)):
        yield dict(seed=seed, **samples[seed])


def intraday(rows):
    for version in VERSIONS:
        days = sorted((r for r in rows if r['variant'] == version),
                      key=lambda r:(r['seed'], r['code'], r['date']))
        seals = [(r['sealed_ticks'], r['reopened']) for r in days]
        if version == 'rqfull':
            baseline = seals
        common, worse, better, lost, added = paired(baseline, seals)
        root = (HERE.parent / 'requote' if version == 'rqfull' else HERE) / version
        width = read(root / 'width.csv')
        keys = {(r['seed'], r['date'], r['code']) for r in days if int(r['seed']) in dip.PRIMARY}
        if len(width) != 875 or {(r['seed'], r['date'], r['code']) for r in width} != keys:
            raise ValueError('逐笔与日线样本不一致')
        conflicts = [r for r in read(root / 'conflicts.csv') if r['phase'] == 'all']
        if len(conflicts) != 7 or {int(r['seed']) for r in conflicts} != dip.PRIMARY:
            raise ValueError('同主成交样本不完整')
        loss, = [r for r in read(HERE / 'ledger' / version / 'summary.csv') if r['group'] == 'loss_long']
        yield dict(variant=version, common=common, worse=worse, better=better, lost=lost, added=added,
                   both=sum(int(r['both']) for r in width), wide=sum(int(r['wide']) for r in width),
                   peak=max(int(r['peak']) for r in width), same=sum(int(r['qty']) for r in conflicts),
                   **{k:loss[k] for k in ('n','t_next_buy_accounts','t_first_buy','t_next_buy',
                                          'p_first_buy','p_next_buy','stopped_buying_selling')})


if __name__ == '__main__':
    with gzip.open(HERE / 'daily.csv.gz', 'rt') as source:
        windows.write(sys.stdout, list(intraday(list(csv.DictReader(source)))))
