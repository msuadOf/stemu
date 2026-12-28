"""逐侧核对开盘集合竞价剩余股数、首次申报与连续竞价前五分钟缺档。"""
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import json
import sys

SIDES = ('Buy', 'Sell')


def status(row, side):
    own, opposite, limit = (('bids', 'asks', 'lower') if side == 'Buy'
                            else ('asks', 'bids', 'upper'))
    if row[own]:
        return 'present'
    if not row[opposite]:
        return 'empty'
    return 'limit' if row[opposite][0][0] == row[limit] else 'ordinary'


class Day:
    def __init__(self):
        self.tick = 1
        self.orders = {}
        self.pre_accounts = {side: set() for side in SIDES}
        self.repeated = {side: set() for side in SIDES}
        self.stats = {s: dict(side=s, auction=0, aborted=0, withdrawn=0, matched=0,
                              residual=0, pre_submitted=0, pre_aborted=0, pre_retail=0,
                              pre_accounts=0, repeat1=0, repeat5=0, repeat_day=0, first=None,
                              first_kind=None, first_minute_orders=0, return_minute=None,
                              first_submitted_qty=0, first_matched_qty=0,
                              first_active_external_qty=0, ordinary5=0, first_gap=False) for s in SIDES}

    def event(self, row):
        t, kind = row['tick'], row['type']
        expected = 'CallAuction' if t <= 10 else 'PreOpen' if t <= 15 else 'Continuous'
        if t != self.tick or row['phase'] != expected:
            raise ValueError('股票分钟不连续或阶段不符')
        if kind == 'order':
            o = row['fact']['kind']['Submitted']
            data = self.stats[o['side']]
            qty = int(o['qty'])
            if qty <= 0:
                raise ValueError('申报股数不合法')
            if t <= 15:
                if o['order'] in self.orders:
                    raise ValueError('重复的开盘委托')
                self.orders[o['order']] = (o['account'], o['side'], t, qty)
                if t <= 10:
                    data['auction'] += qty
                else:
                    data['pre_submitted'] += 1
                    data['pre_retail'] += int(isinstance(o['motive'], dict) and 'Retail' in o['motive'])
            else:
                account, side = o['account'], o['side']
                if account in self.pre_accounts[side] and account not in self.repeated[side]:
                    self.repeated[side].add(account)
                    data['repeat1'] += int(t == 16)
                    data['repeat5'] += int(t <= 20)
                    data['repeat_day'] += 1
                if t == 16:
                    data['first_minute_orders'] += 1
                    data['first_submitted_qty'] += qty
                if data['first'] is None:
                    data['first'] = t - 15
                    motive = o['motive']
                    data['first_kind'] = next(iter(motive)) if isinstance(motive, dict) else motive
        elif kind == 'cancel' and t <= 15:
            c = row['fact']['kind']['Terminated']
            account, side, origin, qty = self.orders.pop(c['order'])
            if c['account'] != account or not 0 < int(c['qty']) <= qty:
                raise ValueError('开盘委托终止记录不匹配')
            if origin <= 10:
                if t > 10:
                    raise ValueError('竞价转簿后又有开盘单终止')
                key = 'aborted' if c['reason'] == 'Aborted' else 'withdrawn'
                self.stats[side][key] += int(c['qty'])
            elif c['reason'] == 'Aborted':
                self.stats[side]['pre_aborted'] += 1
                self.pre_accounts[side].add(account)
                self.stats[side]['pre_accounts'] = len(self.pre_accounts[side])
        elif kind == 'trade' and t <= 15:
            if t != 10 or row['qty'] <= 0:
                raise ValueError('开盘成交时点或股数异常')
            for data in self.stats.values():
                data['matched'] += row['qty']
        elif kind == 'trade' and t == 16:
            if row['side'] not in SIDES or row['qty'] <= 0:
                raise ValueError('首分钟成交缺少主动方向或股数异常')
            for data in self.stats.values():
                data['first_matched_qty'] += row['qty']
            if row['buyer'] != row['seller']:
                self.stats[row['side']]['first_active_external_qty'] += row['qty']
        elif kind == 'tick':
            for side, data in self.stats.items():
                state = status(row, side)
                if t == 10:
                    residual = data['auction'] - data['aborted'] - data['withdrawn'] - data['matched']
                    if residual < 0 or (residual > 0) != (state == 'present'):
                        raise ValueError(f'竞价余量与拍末有无挂单不符 {row} {data}')
                    data['residual'] = residual
                    data['initial'] = state
                    data['cause'] = ('survived' if residual else 'matched' if data['matched']
                                     else 'terminated' if data['auction'] else 'absent')
                if 11 <= t <= 15 and state != data['initial']:
                    raise ValueError('PreOpen 档位状态变化')
                if t >= 16:
                    if state == 'present' and data['return_minute'] is None:
                        data['return_minute'] = t - 15
                    if t <= 20 and state == 'ordinary':
                        data['ordinary5'] += 1
                        if t == 16:
                            data['first_gap'] = True
            self.tick += 1
        elif kind not in ('quote', 'trade', 'cancel'):
            raise ValueError(kind)


def analyze(rows):
    rows = iter(rows)
    h = next(rows)
    if (h['type'] != 'start' or h['version'] != 1 or h['ticks_per_minute'] != 1
            or not h['codes'] or h['days'] < 1):
        raise ValueError('需要完整分钟档')
    books = defaultdict(Day)
    for row in rows:
        if row['seed'] != h['seed']:
            raise ValueError('种子变化')
        if row['type'] == 'end':
            if next(rows, None) is not None:
                raise ValueError('结束后仍有数据')
            break
        if row['tick'] <= 252:
            books[row['date'], row['code']].event(row)
    else:
        raise ValueError('没有结束标记')
    dates = {d for d, _ in books}
    if (len(dates) != h['days'] or set(books) != {(d, c) for d in dates for c in h['codes']}
            or any(day.tick != 253 for day in books.values())):
        raise ValueError('缺少股票日或分钟')
    return [dict(seed=h['seed'], date=d, code=c, **data)
            for (d, c), day in sorted(books.items()) for data in day.stats.values()]


def replay(path):
    with open(path) as f:
        return analyze(map(json.loads, f))


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=14) as pool:
        groups = list(pool.map(replay, sys.argv[1:]))
    if not groups or len({g[0]['seed'] for g in groups}) != len(groups):
        raise ValueError('无种子或重复')
    writer = csv.DictWriter(sys.stdout, fieldnames=list(groups[0][0]), lineterminator='\n')
    writer.writeheader()
    for group in sorted(groups, key=lambda g: g[0]['seed']):
        writer.writerows(group)
