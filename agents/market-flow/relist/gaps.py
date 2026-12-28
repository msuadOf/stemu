"""按侧统计连续竞价拍末缺档，记录首次缺档前最后一次从有到无的 Quote 邻接事件。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
import sys


class SideGap:
    def __init__(self):
        self.visible = None
        self.event = 'initial'
        self.run = None

    def quote(self, visible, previous):
        if self.visible and not visible:
            self.event = previous
        self.visible = visible

    def close(self, visible, *, tick=None):
        # 分钟档连续竞价最后一拍处于切换边界。仅把可见侧消失单列，
        # 不归因于最后一笔委托、成交或撤单，其他不一致仍然报错。
        if tick == 252 and self.visible and not visible:
            self.visible = False
            return 'boundary_snapshot', self.run is None
        if self.visible is not None and self.visible != visible:
            raise ValueError('拍末与最新公开报价不一致')
        self.visible = visible
        if visible:
            self.run = None
            return None
        start = self.run is None
        if start:
            self.run = self.event
        return self.run, start


def period(tick):
    return 'first' if tick == 16 else 'next4' if tick <= 20 else 'later'


def state(row, side):
    opposite, limit = ('bids', 'upper') if side == 'ask' else ('asks', 'lower')
    if not row[opposite]:
        return 'empty'
    return 'limit' if row[opposite][0][0] == row[limit] else 'inside'


def replay(path):
    totals = defaultdict(Counter)
    books = defaultdict(lambda: (SideGap(), SideGap()))
    last = {}
    ticks = Counter()
    with open(path) as f:
        rows = map(json.loads, f)
        h = next(rows)
        if h['type'] != 'start' or h['version'] != 1 or h['ticks_per_minute'] != 1:
            raise ValueError('只接受完整分钟日志')
        for r in rows:
            if r['seed'] != h['seed']:
                raise ValueError('种子不同')
            kind = r['type']
            if kind == 'end':
                if next(rows, None) is not None:
                    raise ValueError('结束后仍有数据')
                break
            if r['phase'] != 'Continuous':
                continue
            k = r['date'], r['code']
            if r['tick'] != ticks[k] + 16:
                raise ValueError('非连续分钟')
            if kind == 'quote':
                q = r['fact']['kind']['Quote']
                for side, book in zip(('bid', 'ask'), books[k]):
                    book.quote(q[side + '_cents'] is not None, last.get(k, 'initial'))
            elif kind == 'tick':
                ticks[k] += 1
                for side, book in zip(('bid', 'ask'), books[k]):
                    gap = book.close(bool(r[side + 's']), tick=r['tick'])
                    if gap:
                        event, start = gap
                        totals[k[1], side, event, state(r, side), period(r['tick'])].update(minutes=1, starts=int(start))
                if not r['asks'] and not r['bids']:
                    totals[k[1], 'both', 'overlap', 'empty', period(r['tick'])].update(minutes=1)
            elif kind not in ('order', 'cancel', 'trade'):
                raise ValueError(kind)
            last[k] = kind
        else:
            raise ValueError('没有结束记录')
    days = {d for d, _ in ticks}
    if (len(days) != h['days'] or set(ticks) != {(d, c) for d in days for c in h['codes']}
            or any(t != 237 for t in ticks.values())):
        raise ValueError('股票分钟缺失')
    return h['seed'], totals


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=7) as pool:
        data = list(pool.map(replay, sys.argv[1:]))
    if not data or len(set(s for s, _ in data)) != len(data):
        raise ValueError('无种子或重复')
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow(('seed', 'code', 'side', 'event', 'state', 'period', 'starts', 'minutes'))
    for seed, groups in sorted(data):
        for key, counts in sorted(groups.items()):
            writer.writerow((seed, *key, counts['starts'], counts['minutes']))
