"""按股票日追踪连续竞价拍末宽价差的次数和最长持续分钟。"""
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
import sys


class Window:
    def __init__(self):
        self.wide = self.both = self.runs = self.current = self.peak = self.minutes = 0

    def step(self, bid, ask):
        self.minutes += 1
        if bid is not None and ask is not None:
            if not 0 < bid < ask:
                raise ValueError('双边盘口价格异常')
            self.both += 1
            if (ask - bid) * 100 >= bid:
                self.runs += self.current == 0
                self.current += 1
                self.peak = max(self.peak, self.current)
                self.wide += 1
                return
        self.current = 0


def replay(path):
    books = defaultdict(Window)
    with open(path) as stream:
        data = map(json.loads, stream)
        h = next(data)
        if h['type'] != 'start' or h['version'] != 1 or h['ticks_per_minute'] != 1:
            raise ValueError('只接受完整分钟档')
        for r in data:
            if r['seed'] != h['seed']:
                raise ValueError('种子不一致')
            if r['type'] == 'end':
                if next(data, None) is not None:
                    raise ValueError('结束后仍有事件')
                break
            if r['type'] == 'tick' and r['phase'] == 'Continuous':
                book = books[r['date'], r['code']]
                if r['tick'] != book.minutes + 16:
                    raise ValueError('连续竞价分钟缺失或重复')
                book.step(*(r[k][0][0] if r[k] else None for k in ('bids', 'asks')))
        else:
            raise ValueError('没有结束记录')
    days = {d for d, _ in books}
    if (len(days) != h['days'] or set(books) != {(d,c) for d in days for c in h['codes']}
            or any(b.minutes != 237 for b in books.values())):
        raise ValueError('股票日不完整')
    return [(h['seed'], d, c, b.both, b.wide, b.runs, b.peak)
            for (d,c), b in sorted(books.items())]


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=7) as pool:
        groups = list(pool.map(replay, sys.argv[1:]))
    if not groups or len({g[0][0] for g in groups}) != len(groups):
        raise ValueError('种子缺失或重复')
    out = csv.writer(sys.stdout, lineterminator='\n')
    out.writerow(('seed', 'date', 'code', 'both', 'wide', 'runs', 'peak'))
    for rows in sorted(groups):
        out.writerows(rows)
