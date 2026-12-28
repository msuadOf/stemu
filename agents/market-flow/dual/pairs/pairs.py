"""按连续竞价事件重建 InstitutionIntraday 的双边在途关系及外部成交价差。"""
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
from dataclasses import dataclass
from itertools import chain
from fractions import Fraction
import json
import sys

FIELDS = ('orders', 'overlap_orders', 'dual_accounts', 'dual_minutes', 'buy_qty', 'sell_qty',
          'self_trades', 'self_qty', 'paired_accounts', 'paired_qty', 'positive_qty',
          'flat_qty', 'negative_qty', 'spread_cents',
          'self_intraday_plan_qty', 'self_plan_intraday_qty', 'self_intraday_intraday_qty',
          'self_other_qty', 'paired_buy_fee_cents', 'paired_sell_fee_cents',
          'paired_fee_cents', 'paired_after_fee_cents', 'four_orders', 'four_both_filled',
          'four_external_buy', 'four_external_sell')


@dataclass
class Fees:
    side: str
    gross: int = 0
    nominal: int = 0
    paid: int = 0
    paired: int = 0
    external_qty: int = 0

    def execute(self, amount):
        if amount <= 0:
            raise ValueError('成交金额必须为正')
        self.gross += amount
        # 仅适用于本探针的普通股票和 GameConfig::proposed_defaults。
        # 费率按 Money::apply_rate 对浮点乘积取最近偶数，逐笔只扣累计额之差。
        nominal = max(500, round(self.gross * 0.00025)) + round(self.gross * 0.00001)
        if self.side == 'Sell':
            nominal += round(self.gross * 0.0005)
        delta = nominal - self.nominal
        self.paid += min(amount, delta) if self.side == 'Sell' else delta
        self.nominal = nominal

    def allocated(self):
        if not 0 <= self.paired <= self.gross:
            raise ValueError('已配对金额超过整单成交金额')
        return round(Fraction(self.paid * self.paired, self.gross)) if self.paired else 0


@dataclass
class Fill:
    fees: Fees
    eligible: set
    qty: int
    price: int


class Account:
    def __init__(self):
        self.live = {'Buy': set(), 'Sell': set()}
        self.fills = {'Buy': [], 'Sell': []}
        self.overlap = set()
        self.paired = False

    def fill(self, oid, side, qty, price, totals, fees):
        opposite = 'Sell' if side == 'Buy' else 'Buy'
        totals['buy_qty' if side == 'Buy' else 'sell_qty'] += qty
        for earlier in self.fills[opposite]:
            if not qty:
                break
            if not earlier.qty or oid not in earlier.eligible:
                continue
            size = min(earlier.qty, qty)
            earlier.fees.paired += size * earlier.price
            fees.paired += size * price
            qty -= size
            earlier.qty -= size
            delta = price - earlier.price if side == 'Sell' else earlier.price - price
            totals['spread_cents'] += delta * size
            totals['paired_qty'] += size
            totals['positive_qty' if delta > 0 else 'negative_qty' if delta < 0 else 'flat_qty'] += size
            self.paired = True
        # 第一腿成交时冻结当时在途的对侧委托号，不补配后来新挂的委托。
        if qty and self.live[opposite]:
            self.fills[side].append(Fill(fees, self.live[opposite].copy(), qty, price))


class Book:
    def __init__(self):
        self.accounts = defaultdict(Account)
        self.orders = {}
        self.motives = {}
        self.fees = {}
        self.submissions = defaultdict(list)
        self.groups = []
        self.tick = 16
        self.totals = Counter()

    def reduce(self, oid, owner, side, qty, price=None, external=False):
        if oid not in self.orders:
            return
        account, direction, remaining = self.orders[oid]
        if (account != owner or side != direction or not 0 < qty <= remaining):
            raise ValueError('委托身份、方向或数量不符')
        actor = self.accounts[owner]
        if price is not None:
            self.fees[oid].execute(qty * price)
            if external:
                self.fees[oid].external_qty += qty
                actor.fill(oid, side, qty, price, self.totals, self.fees[oid])
        if qty == remaining:
            actor.live[side].remove(oid)
            del self.orders[oid]
        else:
            self.orders[oid] = account, side, remaining - qty

    def remember(self, order):
        oid = order['order']
        if oid in self.motives:
            raise ValueError('委托号重复')
        motive = order['motive']
        self.motives[oid] = 'InstitutionPlan' if isinstance(motive, dict) and 'InstitutionPlan' in motive else motive

    def event(self, row):
        if row['tick'] != self.tick or self.tick > 255:
            raise ValueError('连续竞价分钟不完整')
        kind = row['type']
        if self.tick > 252:
            if row['phase'] != 'ClosingAuction':
                raise ValueError('收盘阶段不符')
            if kind == 'tick':
                self.tick += 1
            elif kind == 'trade':
                for side, key, owner in [('Buy', 'buy_order', 'buyer'), ('Sell', 'sell_order', 'seller')]:
                    self.reduce(row[key], row[owner], side, row['qty'], row['price_cents'])
            return
        if row['phase'] != 'Continuous':
            raise ValueError('连续竞价阶段不符')
        if kind == 'order':
            o = row['fact']['kind']['Submitted']
            oid = o['order']
            self.remember(o)
            if o['motive'] != 'InstitutionIntraday':
                return
            owner, side, qty = int(o['account']), o['side'], int(o['qty'])
            if side not in ('Buy', 'Sell') or qty <= 0:
                raise ValueError('机构日内委托异常')
            self.orders[oid] = owner, side, qty
            self.fees[oid] = Fees(side)
            self.submissions[owner].append(self.fees[oid])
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
                if row['side'] not in ('Buy', 'Sell'):
                    raise ValueError('连续竞价缺少主动方向')
                buy, sell = self.motives[row['buy_order']], self.motives[row['sell_order']]
                roles = (buy, sell) if row['side'] == 'Buy' else (sell, buy)
                if roles == ('InstitutionIntraday', 'InstitutionPlan'):
                    key = 'intraday_plan'
                elif roles == ('InstitutionPlan', 'InstitutionIntraday'):
                    key = 'plan_intraday'
                elif roles == ('InstitutionIntraday', 'InstitutionIntraday'):
                    key = 'intraday_intraday'
                else:
                    key = 'other'
                self.totals['self_' + key + '_qty'] += row['qty']
                self.totals.update(self_trades=1, self_qty=row['qty'])
            for side, key, owner in [('Buy', 'buy_order', 'buyer'), ('Sell', 'sell_order', 'seller')]:
                self.reduce(row[key], row[owner], side, row['qty'], row['price_cents'], not same)
        elif kind == 'tick':
            for legs in self.submissions.values():
                if len(legs) == 4 and sum(leg.side == 'Buy' for leg in legs) == 2:
                    self.groups.append(legs)
            self.submissions.clear()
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
        book = books[row['date'], row['code']]
        if row['tick'] >= 16:
            book.event(row)
        elif row['type'] == 'order':
            book.remember(row['fact']['kind']['Submitted'])
    else:
        raise ValueError('缺少结束记录')
    days = {d for d, _ in books}
    if (len(days) != h['days'] or set(books) != {(d, c) for d in days for c in h['codes']}
            or any(b.tick != 256 for b in books.values())):
        raise ValueError('股票日不完整')
    totals = defaultdict(Counter)
    for (_, code), book in books.items():
        for legs in book.groups:
            buy = sum(leg.external_qty for leg in legs if leg.side == 'Buy')
            sell = sum(leg.external_qty for leg in legs if leg.side == 'Sell')
            book.totals.update(four_orders=1, four_both_filled=int(min(buy, sell) > 0),
                               four_external_buy=buy, four_external_sell=sell)
        for fees in book.fees.values():
            allocated = fees.allocated()
            book.totals['paired_' + fees.side.lower() + '_fee_cents'] += allocated
            book.totals['paired_fee_cents'] += allocated
        book.totals['paired_after_fee_cents'] = book.totals['spread_cents'] - book.totals['paired_fee_cents']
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
