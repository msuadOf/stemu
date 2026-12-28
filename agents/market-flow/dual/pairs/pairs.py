"""按连续竞价事件重建 InstitutionIntraday 的双边在途关系及外部成交价差。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import dataclass
from itertools import chain
import json
import sys

FIELDS = ('orders', 'overlap_orders', 'dual_accounts', 'dual_minutes', 'buy_qty', 'sell_qty',
          'self_trades', 'self_qty', 'paired_accounts', 'paired_qty', 'positive_qty',
          'flat_qty', 'negative_qty', 'spread_cents')


@dataclass
class Fill:
    eligible: set
    qty: int
    price: int


class Account:
    def __init__(self):
        self.live = {'Buy': set(), 'Sell': set()}
        self.fills = {'Buy': [], 'Sell': []}
        self.overlap = set()
        self.paired = False

    def fill(self, oid, side, qty, price, totals):
        opposite = 'Sell' if side == 'Buy' else 'Buy'
        totals['buy_qty' if side == 'Buy' else 'sell_qty'] += qty
        for earlier in self.fills[opposite]:
            if not qty:
                break
            if not earlier.qty or oid not in earlier.eligible:
                continue
            size = min(earlier.qty, qty)
            qty -= size
            earlier.qty -= size
            delta = price - earlier.price if side == 'Sell' else earlier.price - price
            totals['spread_cents'] += delta * size
            totals['paired_qty'] += size
            totals['positive_qty' if delta > 0 else 'negative_qty' if delta < 0 else 'flat_qty'] += size
            self.paired = True
        # 第一腿成交时冻结当时在途的对侧委托号，不补配后来新挂的委托。
        if qty and self.live[opposite]:
            self.fills[side].append(Fill(self.live[opposite].copy(), qty, price))


class Book:
    def __init__(self):
        self.accounts = defaultdict(Account)
        self.orders = {}
        self.seen = set()
        self.tick = 16
        self.totals = Counter()

    def reduce(self, oid, owner, side, qty, price=None):
        if oid not in self.orders:
            return
        account, direction, remaining = self.orders[oid]
        if (account != owner or side != direction or not 0 < qty <= remaining):
            raise ValueError('委托身份、方向或数量不符')
        actor = self.accounts[owner]
        if price is not None:
            actor.fill(oid, side, qty, price, self.totals)
        if qty == remaining:
            actor.live[side].remove(oid)
            del self.orders[oid]
        else:
            self.orders[oid] = account, side, remaining - qty

    def event(self, row):
        if row['tick'] != self.tick or self.tick > 252:
            raise ValueError('连续竞价分钟不完整')
        kind = row['type']
        if kind == 'order':
            o = row['fact']['kind']['Submitted']
            oid = o['order']
            if oid in self.seen:
                raise ValueError('委托号重复')
            self.seen.add(oid)
            if o['motive'] != 'InstitutionIntraday':
                return
            owner, side, qty = int(o['account']), o['side'], int(o['qty'])
            if side not in ('Buy', 'Sell') or qty <= 0:
                raise ValueError('机构日内委托异常')
            self.orders[oid] = owner, side, qty
            self.totals['orders'] += 1
            actor = self.accounts[owner]
            actor.live[side].add(oid)
            if all(actor.live.values()):
                actor.overlap.update(*actor.live.values())
        elif kind == 'cancel':
            c = row['fact']['kind']['Terminated']
            oid = c['order']
            if oid in self.orders:
                _, side, qty = self.orders[oid]
                if int(c['qty']) != qty:
                    raise ValueError('撤单余量不匹配')
                self.reduce(oid, int(c['account']), side, qty)
        elif kind == 'trade':
            same = row['buyer'] == row['seller']
            if same and (row['buy_order'] in self.orders or row['sell_order'] in self.orders):
                self.totals.update(self_trades=1, self_qty=row['qty'])
            for side, key, owner in [('Buy', 'buy_order', 'buyer'), ('Sell', 'sell_order', 'seller')]:
                self.reduce(row[key], row[owner], side, row['qty'], None if same else row['price_cents'])
        elif kind == 'tick':
            self.totals['dual_minutes'] += sum(all(a.live.values()) for a in self.accounts.values())
            self.tick += 1
        elif kind != 'quote':
            raise ValueError(kind)


def analyze(rows):
    rows = iter(rows)
    h = next(rows)
    if (h['type'] != 'start' or h['version'] != 1 or h['ticks_per_minute'] != 1
            or not h['codes'] or h['days'] < 1):
        raise ValueError('仅接受完整分钟档')
    books = defaultdict(Book)
    for row in rows:
        if row['seed'] != h['seed']:
            raise ValueError('种子不符')
        if row['type'] == 'end':
            if next(rows, None) is not None:
                raise ValueError('结束后仍有数据')
            break
        if row['phase'] == 'Continuous':
            books[row['date'], row['code']].event(row)
    else:
        raise ValueError('缺少结束记录')
    days = {d for d, _ in books}
    if (len(days) != h['days'] or set(books) != {(d, c) for d in days for c in h['codes']}
            or any(b.tick != 253 for b in books.values())):
        raise ValueError('股票日不完整')
    totals = defaultdict(Counter)
    for (_, code), book in books.items():
        totals[code].update(book.totals)
        for actor in book.accounts.values():
            totals[code].update(overlap_orders=len(actor.overlap),
                                dual_accounts=int(bool(actor.overlap)), paired_accounts=int(actor.paired))
    return totals


def replay(path):
    with open(path) as f:
        rows = map(json.loads, f)
        h = next(rows)
        return h['seed'], analyze(chain([h], rows))


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=7) as pool:
        data = list(pool.map(replay, sys.argv[1:]))
    if not data or len({s for s, _ in data}) != len(data):
        raise ValueError('缺少种子或种子重复')
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow(('seed', 'code', *FIELDS))
    for seed, totals in sorted(data):
        for code, counts in sorted(totals.items()):
            writer.writerow((seed, code, *(counts[k] for k in FIELDS)))
