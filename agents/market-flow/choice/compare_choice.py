"""按种子、证券、日期固定样本，区分开板变化和触涨样本变化。"""
import csv
import gzip
from pathlib import Path
import sys
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent/'research'))
import windows


def compare(rows):
    tables = {}
    for r in rows:
        key = r['seed'],r['code'],r['date']
        table = tables.setdefault(r['variant'],{})
        if key in table:
            raise ValueError('股票日重复')
        table[key] = {k:v for k,v in r.items() if k != 'variant'}
    base = tables.pop('rqfull')
    for name, trial in tables.items():
        if base.keys() != trial.keys() or len(base)!=4375:
            raise ValueError('配对样本不完整')
        common = [k for k in base if int(base[k]['sealed_ticks']) and int(trial[k]['sealed_ticks'])]
        yield dict(variant=name,changed_seeds=len({k[0] for k in base if base[k]!=trial[k]}),
                   common=len(common),worse=sum(int(base[k]['reopened'])<int(trial[k]['reopened']) for k in common),
                   better=sum(int(base[k]['reopened'])>int(trial[k]['reopened']) for k in common),
                   new_zero=sum(int(base[k]['qty'])>0 and not int(trial[k]['qty']) for k in base),
                   avoided_zero=sum(int(trial[k]['qty'])>0 and not int(base[k]['qty']) for k in base))


if __name__=='__main__':
    with gzip.open(HERE/'daily.csv.gz','rt') as f:
        windows.write(sys.stdout,list(compare(csv.DictReader(f))))
