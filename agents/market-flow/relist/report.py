"""同计划首次重报的完整窗口，按原单提交阶段和方向分层。"""
from collections import Counter
import csv
from pathlib import Path
import sys

VERSIONS = ('fpositive', 'qlive', 'rcover', 'rpartial', 'fpositive-check', 'rcover-check')


def collect(rows):
    totals = Counter(dict.fromkeys(('full', 'tail', 'relisted', 'active', 'passive_only',
                                    'wait_minutes', 'gap_orders', 'gap_minutes', 'none'), 0))
    for row in rows:
        n, active, passive, wait, gaps, minutes = (int(row[k]) for k in (
            'count', 'active_orders', 'passive_only_orders', 'wait_minutes', 'gap_orders', 'gap_minutes'))
        delay = None if row['delay'] == 'none' else int(row['delay'])
        if (n <= 0 or min(active, passive) < 0 or active + passive > n
                or not 0 <= gaps <= n or not gaps <= minutes <= wait <= 5*n
                or (delay is None and active + passive) or (delay is not None and delay < 0)
                or row['censored'] not in ('True', 'False')):
            raise ValueError(f'重报统计不一致 {row}')
        if row['censored'] == 'True':
            totals['tail'] += n
            continue
        totals.update(full=n, wait_minutes=wait, gap_orders=gaps, gap_minutes=minutes)
        if delay is None:
            totals['none'] += n
        elif delay <= 5:
            totals.update(relisted=n, active=active, passive_only=passive)
    return totals


def report(root):
    for version in VERSIONS:
        with (root / (version + '.csv')).open() as f:
            rows = list(csv.DictReader(f))
        expected = set(range(1001, 1008)) if version.endswith('-check') else {7, 13, 42, 89, 503, 607, 709}
        if {int(r['seed']) for r in rows} != expected:
            raise ValueError(f'{version} 种子不齐')
        for field, value in [('all', 'all'), ('side', 'Buy'), ('side', 'Sell'),
                             ('origin', 'Continuous'), ('origin', 'CallAuction')]:
            group = [r for r in rows if field == 'all' or r[field] == value]
            yield dict(variant=version, group=value, **collect(group))


if __name__ == '__main__':
    data = list(report(Path(__file__).resolve().parent))
    writer = csv.DictWriter(sys.stdout, fieldnames=list(data[0]), lineterminator='\n')
    writer.writeheader()
    writer.writerows(data)
