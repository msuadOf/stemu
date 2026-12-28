"""复核秒档最长无成交段内的拍末盘口和新申报。"""
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
import csv
import json
from pathlib import Path
import sys
from scale import HERE, SEEDS, CODES, require, write


class Gap:
    def __init__(self):
        self.best = None
        self.current = None

    def step(self, t, traded, bid, ask, buy, sell, upper, last):
        if traded:
            self.current = None
            return
        if self.current is None:
            self.current = dict(start=t,end=t,length=0,both=0,bid_only=0,ask_only=0,empty=0,buy=0,sell=0,one_cent=0,at_upper_bid=0,at_upper_last=0)
        r = self.current
        r['end'] = t
        r['length'] += 1
        r['both' if bid and ask else 'bid_only' if bid else 'ask_only' if ask else 'empty'] += 1
        r['one_cent'] += bid is not None and ask is not None and ask-bid==1
        r['at_upper_bid'] += bid == upper
        r['at_upper_last'] += last == upper
        r['buy'] += buy
        r['sell'] += sell
        if self.best is None or r['length'] > self.best['length']:
            self.best = r


def replay(path):
    seed = int(path.stem)
    gaps = {c:Gap() for c in CODES}
    counts, times = Counter(), Counter()
    with path.open() as f:
        for r in map(json.loads, f):
            require(r['seed']==seed, '种子不符')
            if r['type'] in ('start','end') or r['phase'] != 'Continuous':
                continue
            code, t = r['code'], r['tick']
            require(t == 901+times[code], '秒档不连续')
            if r['type']=='order':
                counts[code,r['fact']['kind']['Submitted']['side']] += 1
            elif r['type']=='trade':
                counts[code,'trade'] += 1
            elif r['type']=='tick':
                times[code] += 1
                gaps[code].step(t, counts.pop((code,'trade'),0)>0, r['bids'][0][0] if r['bids'] else None,
                                r['asks'][0][0] if r['asks'] else None,
                                counts.pop((code,'Buy'),0), counts.pop((code,'Sell'),0),
                                r['upper'],r['last_cents'])
    require(all(times[c]==14220 for c in CODES), '连续竞价不完整')
    return [dict(seed=seed, code=c, **gaps[c].best) for c in CODES]


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=14) as pool:
        data = [r for g in pool.map(replay,[Path(sys.argv[1])/f'{s}.jsonl' for s in SEEDS]) for r in g]
    with (HERE/'seconds.csv').open() as f:
        expected = {(int(r['seed']),r['code']):int(r['max_silence_s']) for r in csv.DictReader(f) if r['code']!='all'}
    require(expected=={(r['seed'],r['code']):r['length'] for r in data}, '与秒档统计不一致')
    write(sys.stdout,sorted(data,key=lambda r:-r['length']))
