"""按连续竞价到达盘口分解成本，单位为分、股和委托笔数。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
import sys


def best(q):
    return tuple(None if q[k] is None else int(q[k]) for k in ('bid_cents', 'ask_cents'))


def validate_tick(tick, count):
    if tick != 16 + count:
        raise ValueError('连续竞价 tick 缺失或重复')


class Book:
    def __init__(self):
        self.data = defaultdict(Counter)
        self.top = (None, None)
        self.pending = None
        self.orders = {}
        self.improved = set()
        self.filled = set()

    def submit(self, order, side, kind):
        if order in self.orders or side not in ('Buy', 'Sell'):
            raise ValueError('重复或无效委托')
        self.pending = order
        self.orders[order] = kind, side, self.top
        self.data[kind]['orders'] += 1

    def quote(self, bid, ask):
        old_bid, old_ask = self.top
        self.top = bid, ask
        oid, self.pending = self.pending, None
        if oid is None or old_bid is None or old_ask is None:
            return
        kind, side, _ = self.orders[oid]
        price = bid if side == 'Buy' else ask
        if price is not None and old_bid < price < old_ask:
            self.improved.add(oid)
            self.data[kind]['improved'] += 1
            self.data[kind]['concession'] += price-old_bid if side == 'Buy' else old_ask-price

    def trade(self, taker, maker, price, qty, same, before=None):
        if before is not None and before != self.top:
            raise ValueError('逐笔成交前盘口不符')
        self.pending = None
        kind, side, (bid, ask) = self.orders[taker]
        if same:
            self.data[kind]['self_qty'] += qty
            return
        for oid in (maker, taker):
            if oid in self.orders and oid not in self.filled:
                self.filled.add(oid)
                group = self.data[self.orders[oid][0]]
                group['filled'] += 1
                group['improved_filled'] += oid in self.improved
        if bid is None or ask is None:
            self.data[kind]['one_sided_qty'] += qty
            return
        delta = price-ask if side == 'Buy' else bid-price
        if delta < 0 or ask <= bid:
            raise ValueError(f'到达盘口与连续竞价方向冲突 {side} {price} {bid} {ask}')
        row = self.data[kind]
        row['active_qty'] += qty
        row['slip'] += qty*delta
        row['half_x2'] += qty*(ask-bid)
        row['walk_qty'] += qty if delta else 0


def replay(path):
    with open(path) as stream:
        rows = map(json.loads, stream)
        start = next(rows)
        if start['type'] != 'start' or start['ticks_per_minute'] != 1:
            raise ValueError('要求完整分钟档')
        books = defaultdict(Book)
        ticks = Counter()
        for r in rows:
            if r['seed'] != start['seed']:
                raise ValueError('种子不一致')
            event = r['type']
            if event == 'end':
                if next(rows, None) is not None:
                    raise ValueError('结束后仍有记录')
                break
            if r['phase'] != 'Continuous':
                continue
            key = r['date'], r['code']
            b = books[key]
            if event == 'tick':
                validate_tick(r["tick"], ticks[key])
                ticks[key] += 1
                row = b.data['Book']
                row['ticks'] += 1
                if r['bids'] and r['asks']:
                    spread = r['asks'][0][0] - r['bids'][0][0]
                    if spread <= 0:
                        raise ValueError('连续竞价拍末价差异常')
                    row['both'] += 1
                    row['spread'] += spread
                    row['one'] += spread == 1
                    row['wide'] += spread*100 >= r['bids'][0][0]
                b.pending = None
            elif event == 'quote':
                q = r['fact']['kind']['Quote']
                b.quote(*best(q))
            elif event == 'order':
                o = r['fact']['kind']['Submitted']
                motive = o['motive']
                kind = motive if isinstance(motive, str) else next(iter(motive))
                b.submit(o['order'], o['side'], kind)
            elif event == 'trade':
                buy, sell = r['buy_order'], r['sell_order']
                if r['side'] == 'Sell':
                    buy, sell = sell, buy
                b.trade(buy, sell, r['price_cents'], r['qty'], r['buyer'] == r['seller'], best(r['before']))
            elif event == 'cancel':
                b.pending = None
            else:
                raise ValueError(event)
        else:
            raise ValueError('缺少结束记录')
    if (len({d for d, _ in books}) != start['days']
            or set(books) != {(d, c) for d, _ in books for c in start['codes']}
            or any(ticks[k] != 237 for k in books)):
        raise ValueError('连续竞价样本不完整')
    totals = defaultdict(Counter)
    for b in books.values():
        for kind, row in b.data.items():
            totals[kind].update(row)
    return start['seed'], totals


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=7) as pool:
        data = list(pool.map(replay, sys.argv[1:]))
    if not data or len(set(seed for seed, _ in data)) != len(data):
        raise ValueError('缺少样本或种子重复')
    fields = sorted({k for _, totals in data for row in totals.values() for k in row})
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow(['seed','kind',*fields])
    for seed, totals in sorted(data):
        for kind, row in sorted(totals.items()):
            writer.writerow([seed, kind, *(row[f] for f in fields)])
