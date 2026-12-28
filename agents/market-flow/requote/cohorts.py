"""按首小时做 T 净成交、按市价计的费用后盈亏，比较之后撤单到同向再申报的时间。"""
from collections import Counter, defaultdict
import csv
import gzip
import sys
from report import HERE, VERSIONS, write


def identity(row):
    return tuple(row[k] for k in ('seed', 'date', 'code', 'account'))


def classify(version, accounts, events):
    states = {}
    for r in accounts:
        key = identity(r)
        if key in states:
            raise ValueError('账户证券日重复')
        net, pnl = int(r['early_net']), int(r['early_pnl'])
        states[key] = ('long' if net > 0 else 'reduced' if net < 0 else 'even',
                       'none' if not int(r['early_external']) else
                       'gain' if pnl > 0 else 'loss' if pnl < 0 else 'flat')
    counts = defaultdict(Counter)
    seen = set()
    for r in sorted(events, key=lambda r: int(r['cancel_tick'])):
        # 首小时在第 75 拍结束，至第 247 拍撤单至少还可观察五拍连续竞价。
        if not 76 <= int(r['cancel_tick']) <= 247:
            continue
        key, side = identity(r), r['old_side']
        if (key, side) in seen:
            continue
        if key not in states or side not in ('Buy', 'Sell'):
            raise ValueError('撤单缺少有效账户记录或方向')
        seen.add((key, side))
        wait = r['same_t_wait']
        counts[side, *states[key]].update(n=1, missing=int(wait == ''),
                                          within5=int(wait != '' and 0 <= int(wait) <= 5))
    for (side, inventory, result), data in sorted(counts.items()):
        yield dict(variant=version, side=side, inventory=inventory, result=result, **data)


def all_rows(versions=VERSIONS):
    for version in versions:
        ledger = HERE.parent / 'coord' / version if version == 'coord' else HERE / version
        flow = HERE / 'flow' / version if version == 'coord' else HERE / version / 'flow'
        with gzip.open(ledger / 'accounts.csv.gz', 'rt') as a, gzip.open(flow / 'events.csv.gz', 'rt') as e:
            yield from classify(version, csv.DictReader(a), csv.DictReader(e))


if __name__ == '__main__':
    write(sys.stdout, list(all_rows()))
