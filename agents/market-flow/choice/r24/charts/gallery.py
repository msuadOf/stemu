"""复用 R22 分时与逐笔核对，增加两版同步杀跌索引及受理单定位。"""

import csv
import json
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from r22.charts import charts  # noqa: E402

TEMPLATE = HERE.parents[1] / "r22/charts/index.html"
ARMS = {16: ("original", 0), 17: ("original", 1), 316: ("200", 0), 317: ("200", 1)}


def build_index(rows, expected):
    events = {"original": {}, "200": {}}
    found = Counter()
    for row in rows:
        if row["side"] != "S" or int(row["chasing"]) < 2:
            continue
        arm, seed, day, t, qty = (
            int(row[k]) for k in ("arm", "seed", "day", "tick", "chase_qty")
        )
        code = row["code"]
        ids = list(map(int, row["chasing_ids"].split("/")))
        if not (
            arm in ARMS
            and seed in charts.g.SEEDS
            and code in charts.g.CODES
            and 1 <= day <= 25
            and (22 <= t <= 135 or 142 <= t <= 252)
            and row["trend"] == "1"
            and 0 < qty <= int(row["active_qty"])
            and len(ids) == len(set(ids)) == int(row["chasing"]) <= int(row["owners"])
        ):
            raise ValueError(f"同步杀跌记录异常 {row}")
        price, side = ARMS[arm]
        slot = events[price].setdefault(f"{seed}/{day}/{code}", [{}, {}])[side]
        if t in slot:
            raise ValueError(f"同组同股同拍重复 {row}")
        slot[t] = [sorted(ids), qty]
        found[arm] += 1
    if expected.keys() != ARMS.keys() or any(expected[a] != found[a] for a in ARMS):
        raise ValueError(f"同步杀跌总数与风险汇总不符 {expected} {found}")
    return events


def index(root):
    with (root / "summary.csv").open() as f:
        rows = [r for r in csv.DictReader(f) if r["code"] == "all"]
    if len(rows) != len(ARMS):
        raise ValueError("需要两组价格四行风险汇总")
    expected = {int(r["arm"]): int(r["sell_chase_sync"]) for r in rows}
    with (root / "events.csv").open() as f:
        return build_index(csv.DictReader(f), expected)


def name(text):
    return (
        text.replace("机构委托与执行记忆", "机构主动卖出与同步杀跌")
        .replace("执行记忆", "R24 候选")
        .replace("基线", "R22 统一")
        .replace("记忆成交", "R24 候选成交")
        .replace("记忆计划", "R24 候选计划")
        .replace("记忆收盘", "R24 候选收盘")
    )


def patch(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"图廊模板锚点不唯一 {old}")
    return text.replace(old, new)


def render(raw, events):
    # 区分头尾脚本与内嵌压缩数据。版本号不可全局替换，Base64 也可能含 R22。
    opening = '<script id="payload" type="application/json">'
    head, sep, rest = raw.partition(opening)
    payload, end, script = rest.partition("</script>")
    if not sep or not end:
        raise ValueError("缺少分时数据")
    head = name(head.replace("R22 ·", "R24 ·").replace("<b>R22</b>", "<b>R24</b>"))
    head = patch(head, '<div id="info"></div>', (HERE / "controls.html").read_text())
    head = patch(
        head,
        '<option value="pulse">',
        '<option value="sync">同步杀跌附近</option><option value="pulse">',
    )
    head = patch(
        head,
        '<option value="start">',
        '<option value="sync">目标拍优先</option><option value="start">',
    )
    script = name(script)
    hooks = [
        (
            "const indices=[0,1];",
            "const indices=[0,1];\n" + (HERE / "sync.js").read_text(),
        ),
        (
            "async function load(first=false){",
            "async function load(first=false,target=null){",
        ),
        (
            "chart={charts:pair};",
            "chart={charts:pair};\n    wireEvents(seed,day,code,target);",
        ),
        (
            "draw();ledger();",
            'if(target!==null)$("range").value="sync";\n    draw();ledger();',
        ),
        (
            "function span(){",
            'function span(){\n  if($("range").value==="sync")return syncSpan();',
        ),
        (
            "const m=r.marks[t];",
            'const m=r.marks[t];\n    if(r.events[t])svg+=line(x(t),8,x(t),16,"#f7a575",Math.max(3,width*.65));',
        ),
        ("const ends={peak:", "const ends={sync:syncTick,peak:"),
        (
            "track(windowTicks.indexOf(start===end",
            'track(windowTicks.indexOf($("range").value==="sync"?syncTick:start===end',
        ),
        (
            '$("clock").textContent=time(t);',
            '$("clock").textContent=time(t);showEvent(t);',
        ),
        (
            "entries.sort((a,b)=>",
            """const priority=o=>o.start!==syncTick?2:isChase(r,o)?0:1;
    entries.sort((a,b)=>sort==="sync"?priority(a)-priority(b)||a.start-b.start:""",
        ),
        (
            "return `<tr><td>",
            'const chase=isChase(r,o);\n      return `<tr class="${chase?"chase":""}"><td>',
        ),
        ('setOptions("sample",', 'listEvents();\n  setOptions("sample",'),
    ]
    for old, new in hooks:
        script = patch(script, old, new)
    script = patch(script, "/*EVENTS*/null", json.dumps(events, separators=(",", ":")))
    return head + opening + name(payload) + end + script


def main(root):
    events = index(root / "risk-results")
    out = root / "charts"
    out.mkdir()
    charts.main(root)
    page = out / "index.html"
    html = render(page.read_text(), events)
    samples = out / "samples.csv"
    samples.write_text(name(samples.read_text()))
    page.write_text(html)
    print(f"完成双版本分时与同步杀跌索引 {page}", flush=True)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
