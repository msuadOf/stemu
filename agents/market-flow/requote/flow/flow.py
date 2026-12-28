"""按逐笔顺序跟踪连续竞价机构做 T 实际撤单后的第一笔同股同户申报。"""
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import dataclass
import gzip
import io
import json
from pathlib import Path
import sys


@dataclass
class Order:
    tick: int
    owner: int
    side: str
    kind: str
    remaining: int
    external: int = 0
    first_fill: int | None = None


class Day:
    """一个交易日内的一只证券。多个撤单事件可共享下一笔申报。"""

    def __init__(self):
        self.orders = {}
        self.pending = defaultdict(list)
        self.same_t_pending = defaultdict(list)
        self.events = []
        self.tick = 1
        self.sequence = -1

    def submit(self, tick, fact):
        oid, owner = fact['order'], int(fact['account'])
        side, qty, motive = fact['side'], int(fact['qty']), fact['motive']
        if oid in self.orders or side not in ('Buy', 'Sell') or qty <= 0:
            raise ValueError('委托号重复或方向、数量异常')
        kind = ('intraday' if motive == 'InstitutionIntraday' else
                'plan' if isinstance(motive, dict) and 'InstitutionPlan' in motive else 'other')
        self.orders[oid] = Order(tick, owner, side, kind, qty)
        for event in self.pending.pop(owner, ()):
            event['next_order'] = oid
        if kind == 'intraday':
            for event in self.same_t_pending.pop((owner, side), ()):
                event['same_t_order'] = oid

    def cancel(self, tick, fact):
        oid, qty = fact['order'], int(fact['qty'])
        order = self.orders[oid]
        if int(fact['account']) != order.owner or qty <= 0 or order.remaining != qty:
            raise ValueError('终结回报的账户或余量与委托不符')
        order.remaining = 0
        if (16 <= tick <= 252 and order.kind == 'intraday'
                and fact['reason'] in ('Voluntary', 'Reprice')):
            event = dict(account=order.owner, old_order=oid, old_side=order.side,
                         old_external=order.external, cancel_qty=qty, reason=fact['reason'],
                         cancel_tick=tick, remaining_ticks=255-tick, next_order='', same_t_order='')
            self.pending[order.owner].append(event)
            self.same_t_pending[order.owner, order.side].append(event)
            self.events.append(event)

    def trade(self, row):
        qty = row['qty']
        for side, oid, owner in [('Buy', row['buy_order'], row['buyer']),
                                 ('Sell', row['sell_order'], row['seller'])]:
            order = self.orders[oid]
            if order.owner != owner or order.side != side or not 0 < qty <= order.remaining:
                raise ValueError('成交回报与委托不符')
            order.remaining -= qty
            if row['buyer'] != row['seller']:
                order.external += qty
                if order.first_fill is None:
                    order.first_fill = row['tick']

    def event(self, r):
        if r['tick'] != self.tick or self.tick > 255:
            raise ValueError('分钟缺失、重复或越界')
        if (16 <= self.tick <= 252) != (r['phase'] == 'Continuous'):
            raise ValueError('连续竞价阶段与分钟不符')
        if r['type'] == 'tick':
            self.tick += 1
            return
        if r['sequence'] <= self.sequence:
            raise ValueError('日内委托事实乱序')
        self.sequence = r['sequence']
        if r['type'] == 'order':
            self.submit(self.tick, r['fact']['kind']['Submitted'])
        elif r['type'] == 'cancel':
            self.cancel(self.tick, r['fact']['kind']['Terminated'])
        elif r['type'] == 'trade':
            self.trade(r)
        elif r['type'] != 'quote':
            raise ValueError('未知逐笔事件')

    def records(self, seed, date, code):
        for event in self.events:
            nxt = self.orders[event['next_order']] if event['next_order'] != '' else None
            same = self.orders[event['same_t_order']] if event['same_t_order'] != '' else None
            tick = event['cancel_tick']
            yield dict(seed=seed, date=date, code=code, **event,
                       next_kind=nxt.kind if nxt else 'censored',
                       direction=('same' if nxt.side == event['old_side'] else 'opposite') if nxt else '',
                       wait=nxt.tick-tick if nxt else '',
                       first_fill_wait=nxt.first_fill-tick if nxt and nxt.first_fill is not None else '',
                       external=nxt.external if nxt else '',
                       same_t_wait=same.tick-tick if same else '',
                       same_t_external=same.external if same else '')


def analyze(rows):
    rows = iter(rows)
    h = next(rows)
    if (h['type'] != 'start' or h['version'] != 1 or h['ticks_per_minute'] != 1
            or h['days'] <= 0 or not h['codes'] or len(set(h['codes'])) != len(h['codes'])):
        raise ValueError('只接受完整分钟档')
    books = defaultdict(Day)
    for row in rows:
        if row['seed'] != h['seed']:
            raise ValueError('跨种子记录')
        if row['type'] == 'end':
            if next(rows, None) is not None:
                raise ValueError('结束标记后仍有数据')
            break
        books[row['date'], row['code']].event(row)
    else:
        raise ValueError('缺少结束标记')
    dates = {d for d, _ in books}
    if (len(dates) != h['days'] or set(books) != {(d, c) for d in dates for c in h['codes']}
            or any(b.tick != 256 for b in books.values())):
        raise ValueError('日内数据不完整')
    return h['seed'], [r for (d, c), book in sorted(books.items())
                       for r in book.records(h['seed'], d, c)]


def replay(path):
    with open(path) as stream:
        return analyze(map(json.loads, stream))


def window(rows, same_t=False):
    label = 'same_t_' if same_t else ''
    order = 'same_t_order' if same_t else 'next_order'
    observed = [r for r in rows if r[order] != '']
    unique = {}
    for r in observed:
        key = tuple(r[k] for k in ('seed', 'date', 'code', 'account', order))
        qty = int(r[label+'external'])
        if unique.setdefault(key, qty) != qty:
            raise ValueError('再申报委托的成交数量不一致')
    waits = sorted(int(r[label+'wait']) for r in observed)
    stats = dict(censored=len(rows)-len(observed), same_tick=waits.count(0),
                 within5=sum(w <= 5 for w in waits),
                 p50=waits[(len(waits)-1)//2] if waits else '',
                 p95=waits[(len(waits)*95-1)//100] if waits else '',
                 filled=sum(qty > 0 for qty in unique.values()), external=sum(unique.values()))
    stats['orders' if same_t else 'next_orders'] = len(unique)
    return {label+k: v for k, v in stats.items()}


def summarize(rows):
    return dict(cancelled=len(rows), cancelled_qty=sum(int(r['cancel_qty']) for r in rows),
                partial=sum(int(r['old_external']) > 0 for r in rows),
                **{f'{kind}_{side}': sum(r['next_kind'] == kind and r['direction'] == side
                                        for r in rows)
                   for kind in ('plan', 'intraday', 'other') for side in ('same', 'opposite')},
                **window(rows), **window(rows, same_t=True))


def write_events(stream, rows):
    fields = ('seed date code account old_order old_side old_external cancel_qty reason cancel_tick '
              'remaining_ticks next_order same_t_order next_kind direction wait first_fill_wait '
              'external same_t_wait same_t_external').split()
    write(stream, rows, fields)


def write(stream, rows, fields=None):
    writer = csv.DictWriter(stream, fieldnames=fields if fields else list(rows[0]), lineterminator='\n')
    writer.writeheader()
    writer.writerows(rows)


if __name__ == '__main__':
    output = Path(sys.argv[1])
    with ProcessPoolExecutor(max_workers=7) as pool:
        data = sorted(pool.map(replay, sys.argv[2:]), key=lambda pair: pair[0])
    if len(data) != 7 or len({seed for seed, _ in data}) != 7:
        raise ValueError('需要七个不同种子')
    all_rows = [r for _, rows in data for r in rows]
    totals = [dict(seed=seed, **summarize(rows)) for seed, rows in data]
    totals.append(dict(seed='all', **summarize(all_rows)))
    output.mkdir(parents=True, exist_ok=True)
    with gzip.GzipFile(output/'events.csv.gz', 'wb', mtime=0) as binary:
        with io.TextIOWrapper(binary, encoding='utf-8', newline='') as stream:
            write_events(stream, all_rows)
    with (output/'summary.csv').open('w', newline='') as stream:
        write(stream, totals)
