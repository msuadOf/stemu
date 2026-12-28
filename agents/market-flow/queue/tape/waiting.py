"""估计连续竞价机构计划余单在不同等待时点的后续五分钟外部成交频率。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import dataclass, field
import json
import sys

AGES = (0, 1, 5, 10, 30, 60)
HORIZON = 5
END = 252
OUTCOMES = ('external', 'cancel', 'self_only', 'waiting', 'censored')


@dataclass
class Ticket:
    owner: int
    side: str
    qty: int
    start: int
    competitors: set = field(default_factory=set)
    partial: bool = False
    windows: dict = field(default_factory=dict)

    def observe(self, tick, totals):
        if tick in self.windows:
            totals[self.windows.pop(tick)]['waiting'] += 1
        age = tick - self.start
        if age in AGES:
            key = self.side, age, min(2, len(self.competitors)), self.partial
            # 固定五分钟完整观察窗口，临近收盘时不按后续结果决定入组。
            if tick + HORIZON > END:
                totals[key]['censored'] += 1
            else:
                self.windows[tick + HORIZON] = key

    def finish(self, how, totals):
        for key in self.windows.values():
            totals[key][how] += 1
        self.windows.clear()


class Book:
    def __init__(self):
        self.best = (None, None)
        self.live = {}
        self.submitted = set()
        self.pending = None
        self.tick = 16

    def event(self, row, totals):
        tick, kind = row['tick'], row['type']
        if self.tick != tick or tick > END:
            raise ValueError('连续竞价股票分钟缺失或重复')
        pending, self.pending = self.pending, None
        if kind == 'tick':
            for ticket in self.live.values():
                ticket.observe(tick, totals)
            self.tick += 1
        elif kind == 'order':
            o = row['fact']['kind']['Submitted']
            owner, side, qty = int(o['account']), o['side'], int(o['qty'])
            if side not in ('Buy', 'Sell') or qty <= 0 or o['order'] in self.submitted:
                raise ValueError('机构委托异常')
            self.submitted.add(o['order'])
            self.pending = owner, side
            if isinstance(o['motive'], dict) and 'InstitutionPlan' in o['motive']:
                self.live[o['order']] = Ticket(owner, side, qty, tick)
        elif kind == 'quote':
            q = row['fact']['kind']['Quote']
            old = self.best
            self.best = tuple(None if q[k] is None else int(q[k]) for k in ('bid_cents','ask_cents'))
            if pending is None or None in old:
                return
            owner, side = pending
            price = self.best[side == 'Sell']
            # 只识别新单紧跟的报价变更；无法由同价盘口变化推断队列位置。
            if price is not None and old[0] < price < old[1]:
                for ticket in self.live.values():
                    if ticket.owner != owner and side == ticket.side:
                        ticket.competitors.add(owner)
        elif kind == 'cancel':
            c = row['fact']['kind']['Terminated']
            ticket = self.live.pop(c['order'], None)
            if ticket:
                if ticket.owner != int(c['account']) or ticket.qty != int(c['qty']):
                    raise ValueError('终止余量与在途单不符')
                ticket.finish('cancel', totals)
        elif kind == 'trade':
            for side, key, account in [('Buy','buy_order','buyer'), ('Sell','sell_order','seller')]:
                ticket = self.live.get(row[key])
                if ticket is None:
                    continue
                if (ticket.side != side or ticket.owner != row[account]
                        or not 0 < row['qty'] <= ticket.qty):
                    raise ValueError('成交与在途单不符')
                ticket.qty -= row['qty']
                if row['buyer'] != row['seller']:
                    ticket.finish('external', totals)
                    ticket.partial = True
                elif ticket.qty == 0:
                    ticket.finish('self_only', totals)
                if ticket.qty == 0:
                    del self.live[row[key]]
        else:
            raise ValueError(kind)


def analyze(rows):
    rows = iter(rows)
    header = next(rows)
    if (header['type'] != 'start' or header['version'] != 1 or header['ticks_per_minute'] != 1
            or not header['codes'] or header['days'] < 1):
        raise ValueError('要求完整分钟档')
    totals = defaultdict(Counter)
    books = defaultdict(Book)
    for row in rows:
        if row['seed'] != header['seed']:
            raise ValueError('种子不一致')
        if row['type'] == 'end':
            if next(rows, None) is not None:
                raise ValueError('结束后仍有记录')
            break
        if row['phase'] == 'Continuous':
            books[row['date'], row['code']].event(row, totals)
    else:
        raise ValueError('缺少结束标记')
    days = {d for d, _ in books}
    if (len(days) != header['days'] or set(books) != {(d, c) for d in days for c in header['codes']}
            or any(book.tick != END + 1 for book in books.values())):
        raise ValueError('股票日不完整')
    return totals


def replay(path):
    with open(path) as f:
        from itertools import chain
        rows = map(json.loads, f)
        start = next(rows)
        return start['seed'], analyze(chain([start], rows))


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=7) as pool:
        data = list(pool.map(replay, sys.argv[1:]))
    if not data or len(set(seed for seed, _ in data)) != len(data):
        raise ValueError('无种子或种子重复')
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow(['seed', 'side', 'age', 'rivals', 'prior_external', *OUTCOMES])
    for seed, totals in sorted(data):
        for key, counts in sorted(totals.items()):
            writer.writerow([seed, *key, *(counts[k] for k in OUTCOMES)])
