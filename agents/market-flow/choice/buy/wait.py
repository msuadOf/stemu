"""从完整逐笔记录重放初次申买后等到下一分钟的机构投资计划。"""
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import gzip
import io
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / 'loss' / 'dip'))
from dip import Day, PRIMARY, VERIFY, write


class Book(Day):
    def __init__(self):
        super().__init__()
        self.groups = defaultdict(list)
        self.track = {}
        self.volume = 0

    def submit(self, tick, fact):
        super().submit(tick, fact)
        oid = fact['order']
        o = self.orders[oid]
        if 16 <= tick <= 252 and o.kind == 'plan' and o.side == 'Buy':
            if int(fact['plan']['owner']) != o.owner:
                raise ValueError('计划归属不符')
            self.groups[o.owner, int(fact['plan']['sequence'])].append(oid)
            self.track[oid] = dict(qty=o.remaining, active=0, passive=0, same=0,
                                   auction=0, reason='', released=0, end=None)

    def cancel(self, tick, fact):
        super().cancel(tick, fact)
        if fact['order'] in self.track:
            self.track[fact['order']].update(reason=fact['reason'], released=int(fact['qty']), end=tick)

    def trade(self, r):
        super().trade(r)
        self.volume += r['qty']
        continuous = r['phase'] == 'Continuous'
        if (r['side'] not in ('Buy','Sell') if continuous else r['side'] is not None):
            raise ValueError('成交方向与阶段不一致')
        oid = r['buy_order']
        if oid not in self.track:
            return
        key = ('same' if r['buyer'] == r['seller'] else 'auction' if not continuous
               else 'active' if r['side'] == 'Buy' else 'passive')
        if key == 'active' and r['tick'] != self.orders[oid].tick:
            raise ValueError('主动买单不在申报拍成交')
        self.track[oid][key] += r['qty']
        if not self.orders[oid].remaining:
            self.track[oid]['end'] = r['tick']

    def plans(self):
        for (owner, seq), ids in self.groups.items():
            first = self.track[ids[0]]
            start = self.orders[ids[0]].tick
            parts = [self.track[i] for i in ids]
            totals = {k:sum(p[k] for p in parts) for k in ('active','passive','same','auction','released')}
            if any(p['end'] is None for p in parts) or sum(totals.values()) != sum(p['qty'] for p in parts):
                raise ValueError('计划买单余量未闭合')
            active = next((self.orders[i].tick for i in ids if self.track[i]['active']), None)
            wait = first['end'] > start and not first['same'] and (active is None or active > start)
            yield dict(account=owner, plan=seq, orders=len(ids), first_order=ids[0], start=start,
                       first_end=first['end'], first_reason=first['reason'], first_qty=first['qty'],
                       first_filled=first['qty']-first['released'], wait=int(wait),
                       delay=active-start if active is not None else '', **totals)


def replay(path):
    days = defaultdict(Book)
    with path.open() as f:
        rows = map(json.loads, f)
        h = next(rows)
        if (h['type'], h['version'], h['days'], h['ticks_per_minute']) != ('start',1,25,1):
            raise ValueError('需要完整 25 日分钟档')
        for r in rows:
            if r['seed'] != h['seed']:
                raise ValueError('跨种子')
            if r['type'] == 'end':
                if next(rows, None) is not None:
                    raise ValueError('结束后仍有记录')
                break
            b = days[r['date'],r['code']]
            b.event(r)
            if r['type'] == 'tick' and r['tick'] == 255:
                if r['bar']['volume'] != b.volume:
                    raise ValueError('成交量不符')
        else:
            raise ValueError('缺少结束记录')
    if len(days) != 125 or any(b.tick != 256 for b in days.values()):
        raise ValueError('日内数据不全')
    return h['seed'], {k:list(b.plans()) for k,b in days.items()}


def collect(root):
    paths = [path for group in ('trace','rqverify') for path in (root/f'rqfull-{group}').glob('*.jsonl')]
    with ProcessPoolExecutor(max_workers=14) as pool:
        results = list(pool.map(replay, paths))
    if len(results) != 14 or set(dict(results)) != PRIMARY | VERIFY:
        raise ValueError('种子不全或重复')
    with gzip.open(HERE.parents[1]/'loss/daily.csv.gz', 'rt') as f:
        keys = {(int(r['seed']), r['date'], r['code']) for r in csv.DictReader(f)
                if r['variant'] == 'rqfull' and int(r['seed']) in PRIMARY | VERIFY}
    if {(s,d,c) for s, days in results for d,c in days} != keys:
        raise ValueError('股票日不一致')
    return [dict(seed=s,date=d,code=c,**plan) for s, days in sorted(results)
            for (d,c), plans in sorted(days.items()) for plan in plans]


if __name__ == '__main__':
    data = collect(Path(sys.argv[1]))
    with gzip.GzipFile('plans.csv.gz','wb',mtime=0) as stream:
        with io.TextIOWrapper(stream, encoding='utf-8', newline='') as f:
            write(f,data)
