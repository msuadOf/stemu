"""从完整交易日逐笔记录追踪同主成交，保留双方动机组合及交易阶段。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
import sys


class Book:
    def __init__(self):
        self.orders = {}
        self.counts = Counter()
        self.tick = 1

    def record(self, row):
        if row['type'] == 'order':
            o = row['fact']['kind']['Submitted']
            if o['order'] in self.orders:
                raise ValueError('同股同日委托号重复')
            m = o['motive']
            role = ('plan' if isinstance(m, dict) and 'InstitutionPlan' in m else
                    't' if m == 'InstitutionIntraday' else 'other')
            self.orders[o['order']] = int(o['account']), o['side'], role
        elif row['type'] == 'trade' and row['buyer'] == row['seller']:
            legs = []
            for side, key in [('Buy', 'buy_order'), ('Sell', 'sell_order')]:
                owner, direction, role = self.orders[row[key]]
                if owner != row['buyer'] or side != direction or row['qty'] <= 0:
                    raise ValueError('同主成交身份、方向或数量不符')
                legs.append(role)
            kind = 'other' if legs == ['other', 'other'] else '_'.join(sorted(legs))
            self.counts[row['phase'], kind] += row['qty']


def replay(path):
    books = defaultdict(Book)
    with open(path) as stream:
        rows = map(json.loads, stream)
        h = next(rows)
        if h['type'] != 'start' or h['version'] != 1 or h['ticks_per_minute'] != 1:
            raise ValueError('只接受完整分钟档')
        for row in rows:
            if row['seed'] != h['seed']:
                raise ValueError('跨种子')
            if row['type'] == 'end':
                if next(rows, None) is not None:
                    raise ValueError('结束标记后有记录')
                break
            book = books[row['date'], row['code']]
            if book.tick != row['tick']:
                raise ValueError('股票分钟缺失或重复')
            book.record(row)
            if row['type'] == 'tick':
                book.tick += 1
        else:
            raise ValueError('缺结束标记')
    days = {day for day, _ in books}
    if (len(days) != h['days'] or set(books) != {(d, s) for d in days for s in h['codes']}
            or any(b.tick != 256 for b in books.values())):
        raise ValueError('股票日不完整')
    totals = Counter()
    for book in books.values():
        totals.update(book.counts)
    return h['seed'], totals


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=7) as pool:
        result = sorted(pool.map(replay, sys.argv[1:]), key=lambda x: x[0])
    if not result or len({seed for seed, _ in result}) != len(result):
        raise ValueError('缺少种子或重复')
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow(('seed', 'phase', 'roles', 'qty'))
    for seed, totals in result:
        writer.writerow((seed, 'all', 'all', sum(totals.values())))
        for key, qty in sorted(totals.items()):
            writer.writerow((seed, *key, qty))
