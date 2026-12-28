"""按版本汇总独立交易日内的双边成交、盘口与价差，保留原始单位。"""
from collections import Counter
import csv
from pathlib import Path
import sys

VERSIONS = ('dualbase', 'dlevel', 'dmerge', 'selfleg', 'opening')
SEEDS = {'7', '13', '42', '89', '503', '607', '709'}


def results(root, versions=VERSIONS, nested=False):
    for version in versions:
        def read(name):
            file = root / version / f'{name}.csv' if nested else root / f'{version}-{name}.csv'
            with file.open() as f:
                rows = list(csv.DictReader(f))
            if {row['seed'] for row in rows} != SEEDS:
                raise ValueError(f'{version} {name} 种子不一致')
            return rows

        pairs, costs, gaps, opening = map(read, ('pairs', 'cost', 'gaps', 'open'))
        if len(pairs) != 35 or len({(r['seed'], r['code']) for r in pairs}) != 35:
            raise ValueError('缺少账户成交统计')
        if len(opening) != 1750 or len({(r['seed'], r['code'], r['date'], r['side']) for r in opening}) != 1750:
            raise ValueError('开盘统计不全')
        data = Counter()
        for r in pairs:
            data.update({k: int(v) for k, v in r.items() if k not in ('seed', 'code')})
        for r in costs:
            data.update({k: int(r[k]) for k in ('ticks', 'both', 'wide', 'spread', 'one')})
        for r in opening:
            data.update(first_gap=int(r['first_gap'] == 'True'), ordinary5=int(r['ordinary5']))
        for r in gaps:
            if r['state'] == 'empty' and r['side'] != 'both':
                continue
            data[r['state']] += int(r['minutes'])
        if data['ticks'] != 875 * 237 or data['ticks'] - data['both'] != sum(
                data[k] for k in ('empty', 'inside', 'limit')):
            raise ValueError(f'{version} 连续竞价拍末盘口不一致')
        for key in ('empty', 'inside', 'limit'):
            data.setdefault(key, 0)
        yield dict(variant=version, **data)


if __name__ == '__main__':
    data = list(results(Path(__file__).resolve().parent))
    writer = csv.DictWriter(sys.stdout, fieldnames=list(data[0]), lineterminator='\n')
    writer.writeheader()
    writer.writerows(data)
