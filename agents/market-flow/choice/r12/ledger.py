"""专项回归。追踪 R11 两日原始委托、逐笔成交、现金和持仓，策略对照禁止使用本夹具。"""
import csv
import sys

def lines(path):
    with open(path) as f:
        return list(csv.reader(f))

baseline = [x for x in lines(sys.argv[1]) if x[0]=="I" or int(x[1])<=2]
actual = lines(sys.argv[2])
assert len(baseline)==len(actual)
buy=sell=count=0
for old,row in zip(baseline,actual,strict=True):
    if old[0]!="F":
        assert old==row
        continue
    assert row[:-2]==old[:-2]
    count+=1
    buy+=int(row[8])
    sell+=int(row[9])
    assert [buy,sell]==list(map(int,row[-2:]))
    print(f"第 {count} 日买单 {row[2]} 份，实购 {row[6]} 份，原累计 {old[-2]} 分，修复后累计 {buy} 分")
assert count==2 and buy==16638300 and sell==0
