"""交叉核对逐笔同主成交、日内配对、费用和盘口。"""
from collections import Counter
import csv
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / 'dual'))
from compare_dual import SEEDS, results as paired

VERSIONS = ('dualbase', 'coord', 'invent', 'earned', 'qprice', 'opwatch', 'bafter')


def results(root, versions=VERSIONS):
    for row in paired(root, versions, nested=True):
        folder = root / row['variant']
        by_seed, totals, intraday, expected = (Counter() for _ in range(4))
        with (folder / 'pairs.csv').open() as f:
            for r in csv.DictReader(f):
                expected[r['seed']] += int(r['self_qty'])
        with (folder / 'conflicts.csv').open() as f:
            for r in csv.DictReader(f):
                seed, phase, roles, qty = r['seed'], r['phase'], r['roles'], int(r['qty'])
                if (phase, roles) == ('all', 'all'):
                    if seed in totals:
                        raise ValueError('重复种子')
                    totals[seed] = qty
                    continue
                by_seed[seed] += qty
                if phase == 'Continuous':
                    if 't' in roles.split('_'):
                        intraday[seed] += qty
                elif phase not in ('CallAuction', 'ClosingAuction'):
                    raise ValueError('未知交易阶段')
                key = 'continuous_self' if phase == 'Continuous' else 'auction_self'
                row[key] = row.get(key, 0) + qty
        if set(totals) != SEEDS or totals != by_seed or intraday != expected:
            raise ValueError(f'{folder} 全日或连续竞价同主成交不符')
        row['all_self'] = sum(totals.values())
        row.setdefault('continuous_self', 0)
        row.setdefault('auction_self', 0)
        with (folder / 'summary.csv').open() as f:
            total, = [r for r in csv.DictReader(f) if r['result'] == r['inventory'] == 'all']
        for key in 'n negative_mark mark_losses fees gross pnl positive_cost_minutes self_fee_delta'.split():
            row[key] = int(total[key])
        yield row


if __name__ == '__main__':
    data = list(results(Path(__file__).resolve().parent))
    writer = csv.DictWriter(sys.stdout, fieldnames=list(data[0]), lineterminator='\n')
    writer.writeheader()
    writer.writerows(data)
