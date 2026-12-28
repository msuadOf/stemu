"""重放连续竞价成交耗尽一侧后，报价、价格和外部成交的首次恢复。"""
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
import sys

COLUMNS = ('seed', 'date', 'code', 'tick', 'side', 'prior', 'state', 'same_owner',
           'source', 'account', 'quote', 'price', 'external', 'maker')


def value(q, side):
    v = q[side + '_cents']
    return None if v is None else int(v)


class Book:
    def __init__(self):
        self.tick = 16
        self.last = None
        self.orders = {}
        self.active = []
        self.events = []

    def event(self, r):
        t = r['tick']
        if t != self.tick or t > 252:
            raise ValueError('连续竞价分钟缺失或重复')
        kind = r['type']
        if kind == 'order':
            o = r['fact']['kind']['Submitted']
            self.orders[o['order']] = o
        elif kind == 'trade':
            if r['buyer'] != r['seller']:
                for e in self.active:
                    if e['external'] is None:
                        e['external'] = t - e['tick']
                    if (e['maker'] is None and e['quote'] is not None
                            and r['side'] == ('Sell' if e['side'] == 'bid' else 'Buy')):
                        e['maker'] = t - e['tick']
        elif kind == 'quote':
            self.observe(r['fact']['kind']['Quote'])
        elif kind == 'tick':
            for e in self.active:
                if e['state'] is None:
                    other = e.pop('other')
                    e['state'] = ('empty' if other is None else
                                  'limit' if other == r['lower' if e['side'] == 'bid' else 'upper']
                                  else 'inside')
            self.active = [e for e in self.active if e['maker'] is None or e['price'] is None]
            self.tick += 1
        elif kind != 'cancel':
            raise ValueError(kind)
        self.last = r

    def observe(self, q):
        prev = self.last
        for e in self.active:
            side = e['side']
            p = value(q, side)
            if p is None:
                continue
            if e['quote'] is None:
                e['quote'] = self.tick - e['tick']
                order = None
                if prev['type'] == 'order':
                    order = prev['fact']['kind']['Submitted']
                elif prev['type'] == 'trade':
                    order = self.orders.get(prev['buy_order' if side == 'bid' else 'sell_order'])
                if order and order['side'] == ('Buy' if side == 'bid' else 'Sell'):
                    m = order['motive']
                    e['source'] = next(iter(m)) if isinstance(m, dict) else m
                    e['account'] = int(order['account'])
            if e['price'] is None and (p >= e['prior'] if side == 'bid' else p <= e['prior']):
                e['price'] = self.tick - e['tick']
        if not prev or prev['type'] != 'trade':
            return
        side, opposite = ('bid', 'ask') if prev['side'] == 'Sell' else ('ask', 'bid')
        prior = value(prev['before'], side)
        if prior is None or value(q, side) is not None:
            return
        e = dict(tick=self.tick, side=side, prior=prior, state=None, other=value(q, opposite),
                 same_owner=prev['buyer'] == prev['seller'], source=None, account=None,
                 quote=None, price=None, external=None, maker=None)
        self.active.append(e)
        self.events.append(e)


def replay(path):
    books = defaultdict(Book)
    with open(path) as f:
        rows = map(json.loads, f)
        h = next(rows)
        if (h['type'] != 'start' or h['ticks_per_minute'] != 1 or h['version'] != 1
                or h['days'] < 1 or not h['codes']):
            raise ValueError('需要完整分钟档')
        for r in rows:
            if r['seed'] != h['seed']:
                raise ValueError('种子不一致')
            if r['type'] == 'end':
                if next(rows, None) is not None:
                    raise ValueError('结束后仍有数据')
                break
            if r['phase'] == 'Continuous':
                books[r['date'], r['code']].event(r)
        else:
            raise ValueError('缺失结束标记')
    days = {d for d, _ in books}
    if (len(days) != h['days'] or set(books) != {(d, c) for d in days for c in h['codes']}
            or any(b.tick != 253 for b in books.values())):
        raise ValueError('股票日不完整')
    return h['seed'], [dict(e, date=d, code=c, seed=h['seed'])
                       for (d, c), b in sorted(books.items()) for e in b.events]


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=14) as pool:
        data = list(pool.map(replay, sys.argv[1:]))
    if not data or len({s for s, _ in data}) != len(data):
        raise ValueError('种子重复或无输入')
    writer = csv.DictWriter(sys.stdout, fieldnames=COLUMNS, lineterminator='\n')
    writer.writeheader()
    for seed, events in sorted(data):
        writer.writerows(events)
