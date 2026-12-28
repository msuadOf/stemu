"""逐版核对宽价差和撤单后的首次同向委托。"""
import csv
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
for folder in (HERE / 'flow', HERE.parent / 'coord', HERE.parent / 'research'):
    sys.path.insert(0, str(folder))
from windows import summary, combined, write
from compare_coord import results as replay, SEEDS
import flow

VERSIONS = ('coord', 'rqcash', 'rqcross', 'rlearn', 'rqanchor', 'rqboth', 'rfill2', 'rqfull', 'rqadapt')


def results(versions=VERSIONS):
    for version in versions:
        root = HERE.parent / 'coord' if version == 'coord' else HERE
        row, = replay(root, [version])
        with (HERE / version / 'width.csv').open() as f:
            days = list(csv.DictReader(f))
        if (len(days) != 875 or {r['seed'] for r in days} != SEEDS or
                len({(r['seed'], r['date'], r['code']) for r in days}) != 875 or
                any(sum(int(r[k]) for r in days) != row[k] for k in ('wide', 'both'))):
            raise ValueError(f'{version} 宽价差与独立盘口统计不一致')
        row['wide_days'] = sum(int(r['wide']) > 0 for r in days)
        row['wide_peak'] = max(int(r['peak']) for r in days)
        row['wide_top4'] = sum(sorted(int(r['wide']) for r in days)[-4:])
        folder = HERE / 'flow' / version if version == 'coord' else HERE / version / 'flow'
        with (folder / 'summary.csv').open() as f:
            data = list(csv.DictReader(f))
        if len(data) != 8 or {r['seed'] for r in data} != SEEDS | {'all'}:
            raise ValueError('撤单种子不一致')
        total, = [r for r in data if r['seed'] == 'all']
        row.update({f'cancel_{k}':v for k,v in total.items() if k != 'seed'})
        yield row


if __name__ == '__main__':
    write(sys.stdout, list(results()))
