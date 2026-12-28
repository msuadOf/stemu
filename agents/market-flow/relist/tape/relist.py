"""测量 InstitutionPlan 自愿撤单后的同计划重报与同侧缺档。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import dataclass
from itertools import chain
import json
import sys

END = 252
FIELDS = ('count', 'wait_minutes', 'gap_orders', 'gap_minutes',
          'active_orders', 'passive_only_orders')


@dataclass
class Ticket:
    key: tuple
    origin: str
    remaining: int


@dataclass
class Pending:
    start: int
    origin: str
    gaps: int = 0


class Book:
    def __init__(self):
        self.tick = 1
        self.seen = set()
        self.live = {}
        self.pending = {}
        self.relisted = {}
        self.external = defaultdict(set)

    def record(self, side, pending, totals, delay):
        censored = pending.start + 5 > END
        group = side, pending.origin, delay, censored
        waits = END + 1 - pending.start if delay == 'none' else delay
        totals[group].update(count=1, wait_minutes=min(5, waits),
                             gap_orders=int(pending.gaps > 0), gap_minutes=pending.gaps)
        return group

    def submit(self, order, phase, totals):
        oid = order['order']
        if oid in self.seen:
            raise ValueError('重复委托号')
        self.seen.add(oid)
        if not isinstance(order['motive'], dict) or 'InstitutionPlan' not in order['motive']:
            return
        owner, side, plan = int(order['account']), order['side'], order['plan']
        if (side not in ('Buy', 'Sell') or not plan or int(plan['owner']) != owner
                or int(order['qty']) <= 0):
            raise ValueError('计划身份、方向或委托数量异常')
        key = owner, int(plan['sequence']), side
        self.live[oid] = Ticket(key, phase, int(order['qty']))
        pending = self.pending.pop(key, None)
        if pending:
            self.relisted[oid] = self.record(side, pending, totals, self.tick - pending.start)

    def trade(self, row):
        for side, leg, account in [('Buy', 'buy_order', 'buyer'), ('Sell', 'sell_order', 'seller')]:
            oid = row[leg]
            ticket = self.live.get(oid)
            if not ticket:
                continue
            if (ticket.key[0] != row[account] or ticket.key[2] != side
                    or not 0 < row['qty'] <= ticket.remaining):
                raise ValueError('计划单成交异常')
            ticket.remaining -= row['qty']
            if not ticket.remaining:
                del self.live[oid]
            if oid in self.relisted and row['buyer'] != row['seller']:
                if row['side'] not in ('Buy', 'Sell'):
                    raise ValueError('重报成交缺少主动方向')
                self.external[oid].add(row['side'] == side)

    def event(self, row, totals):
        phase, kind = row['phase'], row['type']
        if self.tick != row['tick'] or (phase == 'Continuous') != (16 <= self.tick <= END):
            raise ValueError('缺失或重复股票分钟，或阶段不符')
        if kind == 'order':
            self.submit(row['fact']['kind']['Submitted'], phase, totals)
        elif kind == 'trade':
            self.trade(row)
        elif kind == 'cancel':
            cancel = row['fact']['kind']['Terminated']
            ticket = self.live.pop(cancel['order'], None)
            if ticket:
                if (int(cancel['account']) != ticket.key[0]
                        or int(cancel['qty']) != ticket.remaining):
                    raise ValueError('计划单终止余量或归属异常')
                if phase == 'Continuous' and cancel['reason'] == 'Voluntary':
                    if ticket.key in self.pending:
                        raise ValueError('多笔撤单等待同一计划重报')
                    self.pending[ticket.key] = Pending(self.tick, ticket.origin)
        elif kind == 'tick':
            for oid, modes in self.external.items():
                metric = 'active_orders' if True in modes else 'passive_only_orders'
                totals[self.relisted[oid]][metric] += 1
            self.relisted.clear()
            self.external.clear()
            for (_, _, side), pending in self.pending.items():
                if self.tick < pending.start + 5 and not row['bids' if side == 'Buy' else 'asks']:
                    pending.gaps += 1
                if self.tick == END:
                    self.record(side, pending, totals, 'none')
            self.tick += 1
        elif kind != 'quote':
            raise ValueError(kind)


def analyze(rows):
    rows = iter(rows)
    header = next(rows)
    if (header['type'] != 'start' or header['version'] != 1 or header['ticks_per_minute'] != 1
            or not header['codes'] or header['days'] < 1):
        raise ValueError('要求完整分钟档')
    books = defaultdict(Book)
    totals = defaultdict(Counter)
    for row in rows:
        if row['seed'] != header['seed']:
            raise ValueError('种子不一致')
        if row['type'] == 'end':
            if next(rows, None) is not None:
                raise ValueError('结束后仍有事件')
            break
        if row['tick'] <= END:
            books[row['date'], row['code']].event(row, totals)
    else:
        raise ValueError('缺少结束标记')
    days = {day for day, code in books}
    if (len(days) != header['days'] or set(books) != {(day, c) for day in days for c in header['codes']}
            or any(b.tick != END + 1 for b in books.values())):
        raise ValueError('股票日不完整')
    return totals


def replay(path):
    with open(path) as f:
        rows = map(json.loads, f)
        start = next(rows)
        return start['seed'], analyze(chain([start], rows))


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=7) as pool:
        data = list(pool.map(replay, sys.argv[1:]))
    if not data or len(set(seed for seed, _ in data)) != len(data):
        raise ValueError('无种子或种子重复')
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow(['seed', 'side', 'origin', 'delay', 'censored', *FIELDS])
    for seed, totals in sorted(data):
        for key, counts in sorted(totals.items(), key=lambda pair: str(pair[0])):
            writer.writerow([seed, *key, *(counts[k] for k in FIELDS)])
