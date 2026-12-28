"""共同七种子上的计划再申报和主动成交。"""
import csv
import gzip
import io
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
from wait import HERE, PRIMARY, replay, write
from report import summarize


def compare(base, trial):
    out = []
    for variant, group in [('rqfull',base),('rebid',trial)]:
        if {int(r['seed']) for r in group} != PRIMARY:
            raise ValueError('计划样本种子不匹配')
        for seed in ['all',*sorted(PRIMARY)]:
            sample = group if seed=='all' else [r for r in group if int(r['seed'])==seed]
            out.append(dict(variant=variant,seed=seed,orders=sum(int(r['orders']) for r in sample),
                            **summarize(sample)))
    return out


def read(path):
    with gzip.open(path,'rt') as f:
        return [r for r in csv.DictReader(f) if int(r['seed']) in PRIMARY]


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=7) as pool:
        results = list(pool.map(replay,[Path(sys.argv[1])/f'{s}.jsonl' for s in sorted(PRIMARY)]))
    with gzip.open(HERE.parent/'daily.csv.gz','rt') as f:
        expected = {(int(r['seed']),r['date'],r['code']) for r in csv.DictReader(f)
                    if r['variant']=='rebid' and int(r['seed']) in PRIMARY}
    if len(expected)!=875 or expected!={(s,d,c) for s,days in results for d,c in days}:
        raise ValueError('逐笔与日线日历不一致')
    data = [dict(seed=s,date=d,code=c,**plan) for s,days in results
            for (d,c),plans in sorted(days.items()) for plan in plans]
    with gzip.GzipFile(HERE/'rebid.csv.gz','wb',mtime=0) as stream:
        with io.TextIOWrapper(stream,encoding='utf-8',newline='') as f:
            write(f,data)
    write(sys.stdout, compare(read(HERE/'plans.csv.gz'),read(HERE/'rebid.csv.gz')))
